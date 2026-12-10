//! The `/mesh/rpc` peer RPC wire protocol (requests, operations, responses) and the transport
//! abstraction for opening a peer stream, moved unchanged from goat2-host `mcp/remote_dispatch.rs`
//! (PART_HOT Wave 0b; `goat2_host::mcp::remote_dispatch` re-exports them). The RPC client, the
//! production Pen dialer and the server handlers stay in goat2-host.

use async_trait::async_trait;
use goat2_contracts::{
    BotWorkKindKnown, InputMode, LaunchLineage, ModelSelection, ProjectId, RunId, RuntimeMode,
    ThreadId, WorkspaceStrategy,
};
use goat2_host_api::{
    ErrorCode, OriginReportStatus, ReportDeliveryMode, SurfaceResult, ThreadListArgs,
    ThreadReadArgs, ThreadWaitArgs,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::peer::PeerIo;

// ------------------------------------------------------------------ Peer RPC wire protocol

/// Whether a remote launch was initiated via `thread.launch` or `task.create`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteWorkKind {
    Launch,
    Task,
}

/// Whether an origin report came from an explicit `origin.report` call or from host run observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginReportSource {
    Agent,
    Runtime,
}

/// One authenticated Pen 2 peer RPC request sent on `/mesh/rpc`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerRpcRequest {
    pub req_id: String,
    pub body: PeerRpcBody,
    /// The Pool brain fence of the sending machine, on an agent-origin write from the Pool's main
    /// bot (`GOAT2_POOL=1`). Sent only to a peer with
    /// [crate::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE]; the receiver checks it again before
    /// the write runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brain_fence: Option<PeerBrainFence>,
}

impl PeerRpcRequest {
    /// A request without a brain fence.
    pub fn new(req_id: impl Into<String>, body: PeerRpcBody) -> Self {
        Self {
            req_id: req_id.into(),
            body,
            brain_fence: None,
        }
    }
}

/// The brain lease a dispatch from the Pool's main bot went out under: `machine` held the Pool's
/// brain with `fence` when it sent the request. Every field is required: a fence without its
/// machine or number is refused as a bad frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerBrainFence {
    /// The sending bot's id on its machine (for the refusal text and logs; the lease is the Pool's).
    pub bot_id: String,
    /// The sending machine's id in the Pool record (its device id): must be the Pen-proved peer.
    pub machine: String,
    /// The brain lease's fence token (goat2-control `PoolBrainLease::fence`).
    pub fence: u64,
}

/// Peer RPC operation variants.
/// Wire enum: variants are built once per RPC and serialized, so their size difference is harmless.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PeerRpcBody {
    UiNewThreadOptions {},
    UiListRefs {
        request: UiListRefsRequest,
    },
    UiStartThread {
        request: UiStartRequest,
    },
    UiThreadControl {
        #[serde(deserialize_with = "deserialize_ui_thread_control")]
        frame: goat2_contracts::ClientFrame,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        from_phone: bool,
    },
    UiThreadPanel {
        #[serde(deserialize_with = "crate::ws::remote_panel::deserialize_ui_thread_panel")]
        frame: Box<goat2_contracts::ClientFrame>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        include_review_hunks: bool,
    },
    /// Machine-scoped settings and provider reads/mutations ([crate::peer::MESH_CAP_UI_REMOTE_SETTINGS]).
    /// Closed allowlist; requires [crate::peer::PeerCapability::ManageSettings] (full peers only).
    UiSettings {
        #[serde(deserialize_with = "crate::ws::remote_settings::deserialize_ui_settings")]
        frame: Box<goat2_contracts::ClientFrame>,
    },
    /// A person's Add project on this machine from another machine's UI
    /// ([crate::peer::MESH_CAP_UI_REMOTE_ADD_PROJECT], lane RP): `browse_directory`,
    /// `open_project_folder` or `create_project` without `machine`. Closed allowlist; requires
    /// [crate::peer::PeerCapability::ControlThreads].
    UiProjects {
        #[serde(deserialize_with = "crate::ws::remote_projects::deserialize_ui_projects")]
        frame: Box<goat2_contracts::ClientFrame>,
    },
    /// Target-side partial patch of an existing provider instance (`enabled` and/or `codeMode`),
    /// preserving authoritative `driver`, `acpAgentId`, `displayName`, secrets, and other config
    /// keys on the target host without round-tripping sanitized snapshots. Requires
    /// [crate::peer::PeerCapability::ManageSettings] (full peers only).
    UiPatchProviderInstance {
        client_request_id: String,
        instance_id: goat2_contracts::ProviderInstanceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code_mode: Option<goat2_contracts::ProviderCodeMode>,
    },
    /// A person's provider step on this machine from another one
    /// ([crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_FLOWS]): install, sign-in, sign-out or the ACP
    /// registry, run here with this machine's own CLI and credential store. Closed allowlist;
    /// requires [crate::peer::PeerCapability::ControlThreads] (full peers only). A
    /// `provider_auth_respond` carries what the person typed: never logged or stored.
    UiProviderFlow {
        #[serde(deserialize_with = "crate::ws::remote_settings::deserialize_ui_provider_flow")]
        frame: Box<goat2_contracts::ClientFrame>,
    },
    /// The Home asks this machine, an OpenCodex Child, for a fenced sync bound to the Home's link to it
    /// ([crate::peer::MESH_CAP_OPENCODEX_CHILD_SYNC], P1-03.1). Needs [crate::peer::PeerCapability::RemoteUpdate] (full
    /// peers only). The answer is a [goat2_contracts::OpenCodexChildSyncOutcome].
    OpencodexChildSync {
        link_id: String,
    },
    /// Another machine's Update dialog asks this machine for its own update check
    /// ([crate::peer::MESH_CAP_FLEET_UPDATE_REPORT], #4264). Read-only; needs
    /// [crate::peer::PeerCapability::RemoteUpdate] (full peers only). The answer is a
    /// [goat2_contracts::FleetUpdateCheckResult] of this machine (rows keyed `local`), `checkingMore` while its
    /// runtime probe still runs.
    FleetUpdateReport {
        include_runtimes: bool,
    },
    /// Another machine of the fleet sets this machine's own cordon/drain state
    /// ([crate::peer::MESH_CAP_MACHINE_DRAIN], #4438). Needs [crate::peer::PeerCapability::ManageSettings]
    /// (owner-trusted full peers only). The answer is this machine's drain transition result
    /// (`nodeId`, `drainState`, `acceptingPlacements`, `activeRuns`), and the new state rides every later
    /// `/mesh/host_status` as `drainState`.
    MachineDrain {
        action: MachineDrainAction,
        /// The receiver's drain fence the sender read just before (a `read` answer's `fence`). A change is
        /// refused (`drain_changed`) once the receiver's fence moved on, so a delayed request never undoes a later
        /// change. Required for every action except `read`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_fence: Option<String>,
    },
    /// The hub that decommissions this machine (#4437, [crate::peer::MESH_CAP_MACHINE_DECOMMISSION]) asks it to
    /// plan (`plan`: read only) or to run its own teardown (`finalize`: stop and uninstall the host, wipe the asked-for
    /// local data, leave the Pen 2 mesh). `confirmDeviceId` must be this machine's own device id. Needs
    /// [crate::peer::PeerCapability::ManageSettings] (owner-trusted full peers only).
    MachineDecommission {
        step: MachineDecommissionStep,
        confirm_device_id: String,
        #[serde(default)]
        request: MachineDecommissionTargetRequest,
    },
    /// A hub that decommissioned a machine asks this machine to forget it too (#4437,
    /// [crate::peer::MESH_CAP_MACHINE_FORGET]): its binding, hidden flag and outbound drain entry go. Needs
    /// [crate::peer::PeerCapability::ManageSettings].
    MachineForget {
        device_id: String,
    },
    /// Another machine's Update dialog asks this machine to apply some of its own updates
    /// ([crate::peer::MESH_CAP_FLEET_UPDATE_APPLY]): ids as this machine reports them (`local:server`,
    /// `local:<runtime>`); any other id is refused. Needs [crate::peer::PeerCapability::RemoteUpdate] (full peers
    /// only). The answer is a [goat2_contracts::FleetUpdateApplyResult] keyed the same way, written before a server
    /// update restarts this machine's host.
    FleetUpdateApply {
        #[serde(default)]
        server_ids: Vec<String>,
        #[serde(default)]
        runtime_ids: Vec<String>,
        /// A person's "Force update now" (#4750): run the rows even while threads work on this machine.
        /// Absent (and from askers before it): the rows wait while threads work here.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// A person's attachment for one of the receiving host's threads ([crate::peer::MESH_CAP_UI_ATTACHMENTS]):
    /// the receiver makes (or finds) its own upload for these bytes and answers
    /// [UiAttachmentOffered]. Needs the same peer capability as [PeerRpcBody::UiThreadControl].
    UiAttachmentOffer {
        thread_id: ThreadId,
        /// The sender's id for these bytes (its draft upload). The receiver keys its upload by it
        /// and the Pen-proved peer, so a resend of the same bytes finds the same upload.
        source_id: String,
        attachment: UiAttachmentMeta,
        /// SHA-256 of the bytes (lower-case hex), checked by the receiver once they are stored.
        sha256: String,
    },
    /// The next bytes of an offered attachment, in order, at most [REMOTE_ATTACHMENT_CHUNK_BYTES]
    /// each. The sender waits for each answer before the next chunk. The answer to the `last`
    /// chunk is [UiAttachmentStored].
    UiAttachmentChunk {
        thread_id: ThreadId,
        attachment_id: String,
        offset: u64,
        /// Base64 (standard alphabet, padded).
        data: String,
        last: bool,
    },
    /// A URL for one of the receiving host's thread files ([crate::peer::MESH_CAP_UI_ASSETS]): the
    /// sender cleared `machine` from a person's `create_asset_url` or `workspace_asset_url`, and
    /// the receiver runs it as its own command (its thread, blob and workspace checks) and answers
    /// its [goat2_contracts::mcp_app::AssetUrl]. The sender keeps that URL's token to itself.
    UiAssetOpen {
        #[serde(deserialize_with = "deserialize_ui_asset_open")]
        frame: goat2_contracts::ClientFrame,
    },
    /// Bytes of an asset the receiver minted for [PeerRpcBody::UiAssetOpen], at most
    /// [REMOTE_ASSET_CHUNK_BYTES] from `offset`. Answer: [UiAssetChunk].
    UiAssetRead {
        /// The token of the receiver's own asset URL.
        token: String,
        offset: u64,
        len: u32,
    },
    /// Before an agent's operation with attachments ([crate::peer::MESH_CAP_REMOTE_ATTACHMENTS]): the
    /// owner authorizes `callerThreadId` for `operation` and answers [AgentAttachmentPrepared].
    AgentAttachmentPrepare {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        operation: AgentAttachmentOp,
        /// The operation's own key (its clientRequestId; the correlation id of an unkeyed launch).
        key: String,
        /// The files, in the order they are offered (at most 8).
        manifest: Vec<AgentAttachmentManifestEntry>,
    },
    /// One file of a grant: as [PeerRpcBody::UiAttachmentOffer], for the grant's thread (or its
    /// staging area), `index` its place in the grant's manifest.
    AgentAttachmentOffer {
        grant: String,
        index: u32,
        source_id: String,
        attachment: UiAttachmentMeta,
        sha256: String,
    },
    /// The next bytes of a granted file, as [PeerRpcBody::UiAttachmentChunk].
    AgentAttachmentChunk {
        grant: String,
        attachment_id: String,
        offset: u64,
        /// Base64 (standard alphabet, padded).
        data: String,
        last: bool,
    },
    /// `artifact.pull` ([crate::peer::MESH_CAP_REMOTE_ARTIFACTS]): the owner admits `path` inside
    /// `threadId`'s boundary (a thread the caller may read), hashes it from the opened handle and
    /// keeps that handle in a session. Answer: [ArtifactOpened].
    ArtifactOpen {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
        path: String,
    },
    /// Bytes of an open artifact session from `offset`, at most [ARTIFACT_CHUNK_BYTES], read from
    /// its pinned handle. Answer: [ArtifactBytes].
    ArtifactRead {
        session: String,
        offset: u64,
        len: u32,
    },
    /// `artifact.push`: a file of `sizeBytes` bytes with this digest for `threadId`'s
    /// `artifacts/` folder under `name` (one path component). Answer: [ArtifactPutStarted].
    ArtifactPutBegin {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        thread_id: ThreadId,
        name: String,
        size_bytes: u64,
        /// SHA-256 of the bytes, lower-case hex.
        sha256: String,
        /// The caller's clientRequestId: the owner answers a retry of it with the file it
        /// published for it.
        key: String,
    },
    /// The next bytes of a put session, at `offset` = the bytes received so far. Answer:
    /// [ArtifactPutProgress].
    ArtifactPutChunk {
        session: String,
        offset: u64,
        /// Base64 (standard alphabet, padded).
        data: String,
        last: bool,
    },
    /// Bytes of one version of a durable artifact the receiver owns ([crate::peer::MESH_CAP_UI_ARTIFACTS],
    /// GOAT Artifacts P1-C), at most [REMOTE_ASSET_CHUNK_BYTES] from `offset`; `version` none = the
    /// latest. Answer: [UiArtifactChunk]. The sender hashes the whole text against its
    /// `contentSha256` before it serves anything.
    UiArtifactRead {
        artifact_id: goat2_contracts::ArtifactId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<u32>,
        offset: u64,
        len: u32,
    },
    LaunchThread {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        correlation_id: String,
        work_kind: RemoteWorkKind,
        title: String,
        #[serde(default)]
        project_id: Option<ProjectId>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        scratch: Option<bool>,
        #[serde(default)]
        model_selection: Option<ModelSelection>,
        #[serde(default)]
        fallback_model_selection: Option<ModelSelection>,
        #[serde(default)]
        runtime_mode: Option<RuntimeMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
        #[serde(default)]
        workspace_strategy: Option<WorkspaceStrategy>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default = "default_true")]
        notify_on_completion: bool,
        #[serde(default)]
        report_delivery: ReportDeliveryMode,
        #[serde(default)]
        client_request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_thread_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launched_by: Option<LaunchLineage>,
        /// What the launching bot dispatched this thread for; the receiver records it on the new
        /// card. Sent only to a peer with [crate::peer::MESH_CAP_REMOTE_DISPATCH_BOT_WORK_KIND].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_work_kind: Option<BotWorkKindKnown>,
        /// The grant the first input's files were staged under (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<String>,
        /// The owner's staged uploads for the first input (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<goat2_contracts::ChatAttachment>,
    },
    SendThread {
        caller_thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_runtime_mode: Option<RuntimeMode>,
        thread_id: ThreadId,
        text: String,
        #[serde(default)]
        mode: Option<InputMode>,
        #[serde(default)]
        client_request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
        /// The grant the files were uploaded under (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<String>,
        /// The owner's uploads of the thread for this message (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<goat2_contracts::ChatAttachment>,
    },
    ReadThread {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
        #[serde(default)]
        before: Option<u64>,
        #[serde(default)]
        limit: Option<u32>,
    },
    ReadThreadOptions {
        caller_thread_id: ThreadId,
        args: ThreadReadArgs,
    },
    ListThreads {
        caller_thread_id: ThreadId,
        args: ThreadListArgs,
    },
    StatusThread {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
    },
    /// Agent- or outside-client-origin wait on a thread of this peer; `args` carries no `host`. In
    /// reply mode ([crate::peer::MESH_CAP_REMOTE_WAIT_REPLY]) it is answered with a
    /// `ThreadReplyWait` value; otherwise ([crate::peer::MESH_CAP_REMOTE_WAIT_RUN]) with the
    /// run-end answer of a local `thread.wait` (`released`: completed, idle or timeout).
    WaitThread {
        caller_thread_id: ThreadId,
        args: ThreadWaitArgs,
    },
    /// Agent-origin `thread.stop` of a thread on this peer (`MESH_CAP_REMOTE_STOP`): stops its
    /// current run and sends it nothing. Without `callerRuntimeMode` (an older sender) only a thread
    /// the caller launched here; with it ([crate::peer::MESH_CAP_REMOTE_STOP_ANY] peers only) the
    /// thread a remote send would reach: its launcher, or any thread not above that mode for a full peer.
    StopThread {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_runtime_mode: Option<RuntimeMode>,
    },
    /// The launcher's cancel of a thread it launched on this peer (`MESH_CAP_REMOTE_CANCEL`): a
    /// running run ends interrupted with `reason` and `stoppedBy`, a start under way does not
    /// happen, queued input stays held, and so for the threads it started on this peer. The
    /// thread is named by `threadId`, or by the launch's `correlationId` when the launcher never
    /// got the launch's answer. Sent only to a peer that advertises the capability.
    CancelThread {
        caller_thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<ThreadId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        correlation_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped_by: Option<goat2_contracts::StoppedBy>,
    },
    /// Agent-origin `host.diagnostics` of this peer ([crate::peer::MESH_CAP_REMOTE_DIAGNOSTICS]):
    /// the read-only snapshot with the log filters only (no rescans for another machine). The
    /// receiver redacts the answer before sending it; `callerThreadId` names the asking thread
    /// for the receiver's log only and grants nothing.
    HostDiagnostics {
        caller_thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_logs: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_limit: Option<usize>,
        /// A `HostLogLevel` name (`debug`, `info`, `warn`, `error`), checked by the receiver.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_log_level: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_category: Option<String>,
    },
    /// Agent-origin `screen.phone({ host })` call on a phone of this peer
    /// ([goat2_contracts::remote_phone::REMOTE_PHONE_CAPABILITY], S6 / 6C-3). The receiver needs
    /// [crate::peer::PeerCapability::RemoteDispatch] and admits the call by its own
    /// `remoteLiveAccess.devices`, physical phone rule and agent device access; `callerThreadId` keys
    /// the caller's control lease there and grants nothing. The request type has no fill-secret
    /// method (INV-4).
    PhoneCall {
        caller_thread_id: ThreadId,
        request: goat2_contracts::remote_phone::RemotePhoneRequest,
    },
    /// Agent-origin `thread.interrupt` of a thread on this peer (`MESH_CAP_REMOTE_STOP`): `runId`
    /// only (another run, or none, is left alone), or the active run when `runId` is absent. Who
    /// may is decided as for [Self::StopThread]; an absent `runId` or a `callerRuntimeMode` is sent
    /// only to a [crate::peer::MESH_CAP_REMOTE_STOP_ANY] peer, and a frame without a mode must name
    /// its run.
    InterruptThread {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<RunId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// An outside MCP client's runtime-mode ceiling: the peer refuses (atomically, in the
        /// thread's actor) when the thread's current mode is above it, as the local interrupt does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ceiling: Option<RuntimeMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_runtime_mode: Option<RuntimeMode>,
    },
    /// Agent-origin `queue.list` or `queue.read` with `host` ([crate::peer::MESH_CAP_REMOTE_QUEUE]):
    /// `args` are that path's MCP arguments without `host`, `threadId` required; the thread's
    /// launcher, or a full peer for any thread, reads its queue.
    QueueRead {
        caller_thread_id: ThreadId,
        path: String,
        args: Value,
    },
    /// Agent-origin `queue.edit`, `queue.cancel`, `queue.reorder`, `queue.resume`,
    /// `queue.promote_to_steer` or `queued_run.start` with `host` ([crate::peer::MESH_CAP_REMOTE_QUEUE]):
    /// for the thread's launcher or, on a full peer, any thread not above `callerRuntimeMode`.
    QueueWrite {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        path: String,
        args: Value,
    },
    /// Agent-origin `project.list` or `project.read` with `host`
    /// ([crate::peer::MESH_CAP_REMOTE_PROJECTS]): a full peer reads this machine's projects, redacted
    /// here before the answer leaves. `args` are the path's MCP arguments without `host`.
    ProjectRead {
        caller_thread_id: ThreadId,
        path: String,
        args: Value,
    },
    /// Agent-origin read of a [crate::remote_surface] path with `host` (`thread.diff`,
    /// `workspace.read`, `pull_request.checks`, `schedule.list`, ...), sent only to a peer
    /// advertising the path's capability: `args` are the path's MCP arguments without `host`
    /// (`machine` for `pull_request.list`). A thread-scoped path names its `threadId`, read for the
    /// thread's launcher or any thread for a full peer; schedules are for full peers only.
    SurfaceRead {
        caller_thread_id: ThreadId,
        path: String,
        args: Value,
    },
    /// Agent-origin write of a [crate::remote_surface] path with `host` (`schedule.create`,
    /// `.update`, `.delete`): for a full peer, never above `callerRuntimeMode`.
    SurfaceWrite {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        path: String,
        args: Value,
    },
    /// Agent-origin `thread.organize` with `host` ([crate::peer::MESH_CAP_REMOTE_ORGANIZE]): the
    /// peer runs `input` (its `threadId` and `clientRequestId` set, `host` cleared) on its own
    /// thread, for the thread's launcher or, on a full peer, any caller, never above
    /// `callerRuntimeMode`.
    OrganizeThread {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        input: goat2_contracts::ThreadOrganizeInput,
    },
    /// Agent-origin `thread.resend` with `host` ([crate::peer::MESH_CAP_REMOTE_RESEND]): the
    /// peer answers the thread's pending "The engine could not start. Retry or drop?" with
    /// `choice`, for the thread's launcher or, on a full peer, any caller, never above
    /// `callerRuntimeMode`; one `clientRequestId` applies once.
    ResendThread {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        thread_id: ThreadId,
        choice: goat2_host_api::ResendChoice,
        client_request_id: String,
    },
    /// Agent-origin `decision.list` of the threads the caller launched on this peer
    /// ([crate::peer::MESH_CAP_REMOTE_DECISIONS]): their open items, or with `status` their
    /// history. Items above `callerRuntimeMode` (or the launch's ceiling) need the person.
    DecisionList {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<goat2_contracts::DecisionStatus>,
        /// The launcher's page: items after this `decision.list` cursor, at most `limit`
        /// (1 to 100), with `truncated` when more follow.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Agent-origin `decision.read` of one open item of a thread the caller launched on this peer.
    DecisionRead {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        id: String,
    },
    /// Agent-origin `decision.answer` of one open item of a thread the caller launched on this
    /// peer, checked against the full stored request there (`input.host` is not sent).
    DecisionAnswer {
        caller_thread_id: ThreadId,
        caller_runtime_mode: RuntimeMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_thread_title: Option<String>,
        input: goat2_contracts::DecisionAnswerInput,
    },
    /// Agent-origin `screen.app({ host })` ([goat2_contracts::REMOTE_APP_CAPABILITY]): one desktop app
    /// method for this machine's engine. Served on the `/mesh/rpc` socket itself (goat2-host-ws
    /// `ws::remote_app`): owner-trusted full peers only ([crate::peer::PeerCapability::ControlThreads]),
    /// while computer use is on here and within this machine's `remoteLiveAccess.desktop`; a command
    /// naming a secret is refused.
    RemoteApp {
        command: goat2_contracts::RemoteAppCommand,
    },
    DeliverOriginReport {
        correlation_id: String,
        remote_thread_id: ThreadId,
        #[serde(default)]
        run_id: Option<RunId>,
        #[serde(default)]
        sequence: Option<u64>,
        status: OriginReportStatus,
        summary: String,
        source: OriginReportSource,
        #[serde(default)]
        idempotency_key: Option<String>,
        /// The grant the report's files were uploaded under (MESH_CAP_REMOTE_REPORT_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<String>,
        /// The origin's uploads of its thread for this report (MESH_CAP_REMOTE_REPORT_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<goat2_contracts::ChatAttachment>,
    },
    /// The machine holding the Pool's brain sends this machine its replica of the Pool's main bot
    /// (conversation, notes, profile) so this machine can answer for it once it takes the brain over
    /// ([crate::peer::MESH_CAP_POOL_REPLICA], `GOAT2_POOL=1`). Host-origin, never a bot's. Needs
    /// [crate::peer::PeerCapability::ControlThreads] (owner-trusted full peers only). The receiver
    /// takes it only when its own Pool record confirms `replica.fence` is the live brain lease of the
    /// Pen-proved sender and it is newer than every replica and lease it has seen; the answer is a
    /// [goat2_contracts::pool_replica::PoolReplicaAck].
    PoolReplicaPush {
        replica: Box<goat2_contracts::pool_replica::PoolReplica>,
    },
}

/// The answer of a host's generic peer RPC handler to [PeerRpcBody::RemoteApp]: that body is served on
/// the `/mesh/rpc` socket itself (goat2-host-ws `ws::remote_app`) and never reaches the handler from it.
pub fn remote_app_off_socket() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "not_available",
        "Remote app calls are served on the peer socket",
        false,
    )
}

impl PeerRpcBody {
    /// An agent-origin operation that changes something on the receiving machine (starts, sends
    /// to, stops or interrupts a thread, answers a decision, delivers a report). From the Pool's
    /// main bot such a request carries [PeerRpcRequest::brain_fence] and the receiver checks it
    /// before running it. Reads, and the person-origin and host-origin operations, are not agent
    /// writes. The match names every variant: a new one must be classified here.
    pub fn is_agent_write(&self) -> bool {
        match self {
            Self::LaunchThread { .. }
            | Self::SendThread { .. }
            // An agent's files for a thread of the receiver: a write.
            | Self::AgentAttachmentPrepare { .. }
            | Self::AgentAttachmentOffer { .. }
            | Self::AgentAttachmentChunk { .. }
            // A file into a thread's artifacts/ folder on the receiver: a write.
            | Self::ArtifactPutBegin { .. }
            | Self::ArtifactPutChunk { .. }
            | Self::StopThread { .. }
            | Self::InterruptThread { .. }
            // task.cancel of a thread the caller launched on the peer: a write.
            | Self::CancelThread { .. }
            // thread.resend: resends or drops the thread's held input on the peer: a write.
            | Self::ResendThread { .. }
            // A thread.organize on a thread of the peer (settle, pin, snooze, rename...): a write.
            | Self::OrganizeThread { .. }
            // Edits, cancels, reorders, resumes, promotes or starts a thread's queued input there.
            | Self::QueueWrite { .. }
            // Creates, changes or deletes a scheduled task there.
            | Self::SurfaceWrite { .. }
            | Self::DecisionAnswer { .. }
            | Self::DeliverOriginReport { .. } => true,
            // Input to the peer's phone or taking its control is a write. Reading, waiting, and
            // stopping or giving it back are not: a fenced-out bot can still stop a phone it drove.
            Self::PhoneCall { request, .. } => {
                request.method.need() == Some(goat2_contracts::LiveAccessMode::Control)
            }
            Self::ReadThread { .. }
            | Self::ReadThreadOptions { .. }
            | Self::ListThreads { .. }
            | Self::StatusThread { .. }
            // A reply wait only waits and reads the thread (Host::reply_wait_on): no write.
            | Self::WaitThread { .. }
            | Self::QueueRead { .. }
            | Self::ProjectRead { .. }
            // A thread's diff, workspace files, worktree or pull requests, or the schedules: reads.
            | Self::SurfaceRead { .. }
            | Self::DecisionList { .. }
            | Self::DecisionRead { .. }
            // Reads this machine's diagnostics snapshot (no rescans for another machine): no write.
            | Self::HostDiagnostics { .. }
            // Reading a file of a thread the caller may read: no write.
            | Self::ArtifactOpen { .. }
            | Self::ArtifactRead { .. } => false,
            // Person-origin (another machine's UI) and host-origin operations: never a bot's.
            Self::UiNewThreadOptions {}
            | Self::UiListRefs { .. }
            | Self::UiStartThread { .. }
            | Self::UiThreadControl { .. }
            | Self::UiThreadPanel { .. }
            | Self::UiSettings { .. }
            | Self::UiProjects { .. }
            | Self::UiPatchProviderInstance { .. }
            | Self::UiProviderFlow { .. }
            | Self::OpencodexChildSync { .. }
            | Self::FleetUpdateReport { .. }
            | Self::MachineDrain { .. }
            | Self::MachineDecommission { .. }
            | Self::MachineForget { .. }
            | Self::FleetUpdateApply { .. }
            | Self::UiAttachmentOffer { .. }
            | Self::UiAttachmentChunk { .. }
            | Self::UiAssetOpen { .. }
            | Self::UiAssetRead { .. }
            | Self::UiArtifactRead { .. }
            // The Pool's replication between hosts: the receiver checks the replica's own fence
            // (`PoolReplica::fence`) against its Pool record before it writes anything.
            | Self::PoolReplicaPush { .. }
            // Desktop control is a person surface: the owner gates it with remoteLiveAccess.desktop and
            // computer use, not with the Pool brain lease (it never starts, sends to or changes a thread).
            | Self::RemoteApp { .. } => false,
        }
    }
}

/// What a [PeerRpcBody::MachineDecommission] asks the receiving machine to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineDecommissionStep {
    /// Change nothing: answer the machine's drain state, active runs and the exact paths a wipe would remove.
    Plan,
    /// Run the teardown: refused unless the machine no longer accepts placements and (without `interruptRuns`) has
    /// no active run. Idempotent: a second finalize answers the first one's receipt.
    Finalize,
}

/// The teardown a [MachineDecommissionStep::Finalize] runs on the machine itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDecommissionTargetRequest {
    /// Stop this machine's GOAT 2 host and remove its service unit.
    #[serde(default)]
    pub uninstall: bool,
    #[serde(default)]
    pub wipe: goat2_contracts::MachineDecommissionWipe,
    /// Leave the Pen 2 mesh before anything is wiped.
    #[serde(default)]
    pub leave_mesh: bool,
    /// Interrupt this machine's active runs first (`interrupt_and_stop`).
    #[serde(default)]
    pub interrupt_runs: bool,
    /// The hub's decommission this teardown belongs to (its record's creation time): a teardown on record answers
    /// only the same operation with the same request, never another one.
    #[serde(default)]
    pub operation: u64,
}

/// The drain transition a [PeerRpcBody::MachineDrain] asks the receiving machine to apply to itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineDrainAction {
    /// Change nothing: answer the receiver's own drain state and its current fence.
    Read,
    /// Refuse new placements; running work continues.
    Cordon,
    /// Back to active from cordoned, draining or drained (the reverse of every other action).
    Uncordon,
    /// Refuse new placements and let running work finish (draining, or drained at zero runs).
    Drain,
    /// Draining to drained once no run is left; refused otherwise.
    CompleteDrain,
}

impl MachineDrainAction {
    /// The MCP path this action belongs to.
    pub fn path(self) -> &'static str {
        match self {
            Self::Read => "host.status",
            Self::Cordon => "machine.cordon",
            Self::Uncordon => "machine.uncordon",
            Self::Drain => "machine.drain",
            Self::CompleteDrain => "machine.complete_drain",
        }
    }
}

/// Closed person-origin ref listing payload (remote new-worktree base picker).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiListRefsRequest {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
    #[serde(default)]
    pub include_matching_remote_refs: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_kind: Option<goat2_contracts::VcsRefKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Closed person-origin launch payload; it grants no agent-origin authority.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiStartRequest {
    pub client_request_id: String,
    pub title: Option<String>,
    pub model_selection: ModelSelection,
    pub runtime_mode: Option<RuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
    pub cwd: Option<String>,
    pub text: Option<String>,
    pub project_id: Option<ProjectId>,
    pub workspace_strategy: Option<WorkspaceStrategy>,
}

// The UI operation is closed independently of ClientFrame, whose other variants are not
// authorized on the peer surface. The target is always local at the receiving host.
fn deserialize_ui_thread_control<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<goat2_contracts::ClientFrame, D::Error> {
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI command"))?;
    let allowed: &[&str] = match object.get("type").and_then(Value::as_str) {
        Some("artifact_list") => &[
            "type",
            "reqId",
            "clientRequestId",
            "projectId",
            "threadId",
            "kind",
            "limit",
            "cursor",
        ],
        Some("artifact_get") => &["type", "reqId", "clientRequestId", "artifactId"],
        Some("artifact_read_text") => {
            &["type", "reqId", "clientRequestId", "artifactId", "version"]
        }
        Some("artifact_create") => &[
            "type",
            "reqId",
            "clientRequestId",
            "title",
            "kind",
            "text",
            "projectId",
            "threadId",
        ],
        Some("artifact_promote") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "path",
            "title",
            "kind",
        ],
        Some("artifact_restore") => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "expectedVersion",
        ],
        Some("artifact_set_pinned") => &[
            "type",
            "reqId",
            "clientRequestId",
            "artifactId",
            "version",
            "pinned",
        ],
        Some("send_input") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "text",
            "mode",
            "attachments",
            "workspaceStrategy",
            "contextRecords",
            "modelOverride",
        ],
        Some("stop_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("merge_back") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "targetThreadId",
            "runId",
        ],
        Some("memory_turn_receipt") => &["type", "reqId", "clientRequestId", "threadId", "turnId"],
        Some("get_thread_workspace_status") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("restore_thread_workspace") => {
            &["type", "reqId", "clientRequestId", "threadId", "mode"]
        }
        Some("change_thread_workspace") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "workspaceStrategy",
            "expectedWorktreePath",
            "expectedBranch",
        ],
        Some("handoff_worktree") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "branch",
            "baseRef",
            "startFromOrigin",
            "runSetupScript",
            "continuationPrompt",
        ],
        Some("remove_worktree") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "force",
            "deleteBranch",
            "deleteUnsavedBranch",
        ],
        Some("mark_read") => &["type", "reqId", "clientRequestId", "threadId", "seq"],
        // ui_thread_control.worktree_scripts/1: the refusal's run and the digest the person saw;
        // the owner's actor checks both against its own refusal and the file on disk.
        Some("approve_worktree_script") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedRunId",
            "expectedDigest",
        ],
        Some("delete_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("archive_thread") => &["type", "reqId", "clientRequestId", "threadId", "archived"],
        Some("resolve_request") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "requestId",
            "outcome",
            "text",
            "answers",
            "optionId",
        ],
        // ui_thread_control.commands/1 (crate::thread_commands): the sending host cleared `machine`.
        Some("change_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "followUpMode",
            "interactionMode",
            "modelSelection",
            "runtimeMode",
        ],
        Some("edit_queued") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "inputId",
            "text",
        ],
        Some("cancel_queued") => &["type", "reqId", "clientRequestId", "threadId", "inputId"],
        Some("reorder_queued") => &["type", "reqId", "clientRequestId", "threadId", "inputIds"],
        Some("promote_to_steer") => &["type", "reqId", "clientRequestId", "threadId", "inputId"],
        Some("resume_queue") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("retry_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedRunId",
            "skipSetup",
        ],
        Some("stop_agents") => &["type", "reqId", "clientRequestId", "threadId", "targets"],
        Some("rename_thread") => &["type", "reqId", "clientRequestId", "threadId", "title"],
        Some("regenerate_thread_title") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("settle_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "expectedLatestRunId",
        ],
        Some("unsettle_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("set_auto_settle") => &["type", "reqId", "clientRequestId", "threadId", "enabled"],
        Some("snooze_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "snoozedUntil",
        ],
        Some("unsnooze_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("pin_thread") => &["type", "reqId", "clientRequestId", "threadId", "orderKey"],
        Some("unpin_thread") => &["type", "reqId", "clientRequestId", "threadId"],
        Some("get_turn_item") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "itemId",
            "runId",
        ],
        Some("revert_checkpoint") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "restoreFiles",
            "turn",
            "undo",
        ],
        Some("handoff_take_over") => &["type", "reqId", "clientRequestId", "threadId", "requestId"],
        Some("stop_computer_use") => &["type", "reqId", "clientRequestId", "reason"],
        Some("resume_computer_use") => &["type", "reqId", "clientRequestId"],
        // ui_thread_control.secret_answers/1: the value stays out of every error text below.
        Some("answer_secret_request") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "requestId",
            "answer",
        ],
        // ui_thread_control.side_chat_fork/1: a person's side chat of, or fork of, one of this
        // host's threads. No `parent` (an agent's child fork), no `capabilities` (bot session
        // ceiling), and no launch fields: a start must be a user side chat (checked below), which
        // inherits its parent's model, mode and folder.
        Some("start_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "kind",
            "title",
            "sideChatOf",
        ],
        // ui_thread_control.more_commands/1.
        Some("reorder_pinned_thread") => {
            &["type", "reqId", "clientRequestId", "threadId", "orderKey"]
        }
        Some("stop_held_turn") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "nativeTurnId",
        ],
        Some("goal_control") => &["type", "reqId", "clientRequestId", "threadId", "action"],
        // ui_thread_control.mcp_apps/1: never `machine` (no second hop).
        Some("mcp_app_request") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "itemId",
            "request",
        ],
        Some("fork_thread") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "runId",
            "title",
            "worktree",
        ],
        _ => return Err(D::Error::custom("unsupported UI command")),
    };
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(D::Error::custom("unknown UI command field"));
    }
    if object.get("type").and_then(Value::as_str) == Some("remove_worktree")
        && !object.get("threadId").is_some_and(Value::is_string)
    {
        return Err(D::Error::custom("remove_worktree requires threadId"));
    }
    if object.get("type").and_then(Value::as_str) == Some("start_thread")
        && (object.get("kind").and_then(Value::as_str) != Some("user")
            || !object.get("sideChatOf").is_some_and(Value::is_string))
    {
        return Err(D::Error::custom("only a side chat start is a UI command"));
    }
    if object.get("type").and_then(Value::as_str) == Some("answer_secret_request") {
        // A serde type error quotes the offending value, which may be the secret itself.
        return serde_json::from_value(value)
            .map_err(|_| D::Error::custom("invalid answer_secret_request"));
    }
    if object.get("type").and_then(Value::as_str) == Some("mcp_app_request") {
        // Never quote the app's tool arguments or model context in an error.
        return serde_json::from_value(value)
            .map_err(|_| D::Error::custom("invalid mcp_app_request"));
    }
    serde_json::from_value(value).map_err(D::Error::custom)
}

fn default_true() -> bool {
    true
}

/// Raw bytes in one [PeerRpcBody::UiAttachmentChunk] (1 MiB; about 1.4 MB as base64, well under
/// the 8 MiB frame cap).
pub const REMOTE_ATTACHMENT_CHUNK_BYTES: usize = 1024 * 1024;

/// Most bytes one [PeerRpcBody::UiAssetRead] asks for (base64 grows them by a third, under the
/// peer frame limit).
pub const REMOTE_ASSET_CHUNK_BYTES: u32 = 1024 * 1024;

/// Most bytes one [PeerRpcBody::ArtifactRead] or [PeerRpcBody::ArtifactPutChunk] carries (about
/// 1.4 MB as base64, under the 8 MiB frame cap).
pub const ARTIFACT_CHUNK_BYTES: u32 = 1024 * 1024;

/// The answer to [PeerRpcBody::ArtifactOpen]: the session the bytes are read from, and the file's
/// name (its last path component), size and digest as hashed from that handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactOpened {
    pub session: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

/// The answer to [PeerRpcBody::ArtifactRead]: base64 bytes from the offset (fewer than asked only
/// at the end).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactBytes {
    pub data: String,
}

/// The answer to [PeerRpcBody::ArtifactPutBegin]: a session for the bytes, or the path of the file
/// the owner already published for this key (nothing to send).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPutStarted {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// The answer to [PeerRpcBody::ArtifactPutChunk]: bytes received so far and, after the last chunk,
/// the file's absolute path on the owner (its name may have a `-N` suffix) and its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPutProgress {
    pub received: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// The answer to [PeerRpcBody::UiAssetRead]: the bytes from `offset` (fewer than asked at the
/// end), the whole asset's size and type, and its strong ETag when the owner has one (a changed
/// ETag between two chunks means the file changed under the read).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiAssetChunk {
    /// Base64 (standard alphabet, padded).
    pub data: String,
    pub total: u64,
    pub content_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
}

/// The answer to [PeerRpcBody::UiArtifactRead]: bytes of the version's UTF-8 text from `offset`
/// (fewer than asked at the end) and what the whole version is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiArtifactChunk {
    /// Base64 (standard alphabet, padded).
    pub data: String,
    pub total: u64,
    pub version: u32,
    pub version_id: goat2_contracts::ArtifactVersionId,
    /// SHA-256 (lowercase hex) of the whole text.
    pub content_sha256: String,
    pub kind: goat2_contracts::ArtifactKind,
}

/// [PeerRpcBody::UiAssetOpen]'s frame: a person's asset URL request with `machine` cleared, each
/// type with its own closed field list.
fn deserialize_ui_asset_open<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<goat2_contracts::ClientFrame, D::Error> {
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected asset URL request"))?;
    let allowed: &[&str] = match object.get("type").and_then(Value::as_str) {
        Some("create_asset_url") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "attachmentId",
        ],
        Some("workspace_asset_url") => &[
            "type",
            "reqId",
            "clientRequestId",
            "threadId",
            "cwd",
            "relativePath",
        ],
        _ => return Err(D::Error::custom("unsupported asset URL request")),
    };
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(D::Error::custom("unknown asset URL request field"));
    }
    // A person's thread file: the owner checks it belongs to that thread.
    if object.get("threadId").is_none_or(Value::is_null) {
        return Err(D::Error::custom("asset URL request without a thread"));
    }
    serde_json::from_value(value).map_err(D::Error::custom)
}

/// What an offered attachment is, as the sender's upload recorded it. Checked by the receiver
/// against its own limits (a size or type it does not take is refused before any bytes move).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiAttachmentMeta {
    /// `image` or `file`.
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
}

/// What an agent's attachments are for on the receiving host ([PeerRpcBody::AgentAttachmentPrepare],
/// [crate::peer::MESH_CAP_REMOTE_ATTACHMENTS]). The owner authorizes the caller for exactly this
/// operation, and its grant is good for this operation only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AgentAttachmentOp {
    /// A `SendThread` to this thread of the owner.
    Send { thread_id: ThreadId },
    /// The `LaunchThread` with this correlation id (its files are staged before the thread exists).
    Launch { correlation_id: String },
    /// The `DeliverOriginReport` of this dispatch, from the thread it launched
    /// ([crate::peer::MESH_CAP_REMOTE_REPORT_ATTACHMENTS]).
    Report {
        correlation_id: String,
        remote_thread_id: ThreadId,
    },
}

/// One file the sender will offer under a grant, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentAttachmentManifestEntry {
    pub name: String,
    pub size_bytes: u64,
    /// SHA-256 of the bytes, lower-case hex.
    pub sha256: String,
}

/// The answer to [PeerRpcBody::AgentAttachmentPrepare]: `done` when the operation already happened
/// (send nothing, send the operation: it deduplicates), else the grant offers and the operation use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentAttachmentPrepared {
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
}

/// The answer to [PeerRpcBody::UiAttachmentOffer]: the receiver's attachment id, and the
/// attachment itself when the receiver already has these bytes (nothing more to send).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiAttachmentOffered {
    pub attachment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored: Option<goat2_contracts::ChatAttachment>,
}

/// The answer to a [PeerRpcBody::UiAttachmentChunk]: bytes received so far and, after the last
/// chunk, the stored attachment as the receiver's `send_input` takes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiAttachmentStored {
    pub received: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored: Option<goat2_contracts::ChatAttachment>,
}

/// Structured error returned inside a `PeerRpcResponse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerRpcError {
    pub code: ErrorCode,
    pub reason: String,
    pub message: String,
    pub retryable: bool,
}

/// One Pen 2 peer RPC response sent back on `/mesh/rpc`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerRpcResponse {
    pub req_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<PeerRpcError>,
}

impl PeerRpcResponse {
    pub fn ok(req_id: String, value: Value) -> Self {
        Self {
            req_id,
            ok: true,
            value: Some(value),
            error: None,
        }
    }

    pub fn err(
        req_id: String,
        code: ErrorCode,
        reason: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            req_id,
            ok: false,
            value: None,
            error: Some(PeerRpcError {
                code,
                reason: reason.into(),
                message: message.into(),
                retryable,
            }),
        }
    }

    pub fn from_surface(req_id: String, result: SurfaceResult) -> Self {
        match result {
            SurfaceResult::Ok { value, .. } => Self::ok(req_id, value),
            SurfaceResult::Error { error } => Self::err(
                req_id,
                error.code,
                error.reason,
                error.message,
                error.retryable,
            ),
            SurfaceResult::NeedsHuman { handoff, .. } => Self::err(
                req_id,
                ErrorCode::FailedPrecondition,
                "needs_human",
                format!("Remote operation requires human action: {}", handoff.title),
                false,
            ),
        }
    }

    pub fn into_surface(self) -> SurfaceResult {
        if self.ok {
            SurfaceResult::ok(self.value.unwrap_or_else(|| json!({})))
        } else if let Some(err) = self.error {
            SurfaceResult::err(err.code, err.reason, err.message, err.retryable)
        } else {
            SurfaceResult::err(
                ErrorCode::Internal,
                "remote_error",
                "Remote peer returned an empty error",
                true,
            )
        }
    }
}

// ------------------------------------------------------------------ Peer dialer abstraction

/// An opened raw transport stream to a peer's `ws::peer::peer_router`.
pub struct OpenedPeerStream {
    pub stream: PeerIo,
    pub peer_node_id: String,
    pub peer_name: String,
    pub expect_device: Option<String>,
}

/// Why dialing a peer failed (always pre-send: nothing ran on the remote peer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteDialError {
    UnknownPeer(String),
    Unreachable(String),
}

impl RemoteDialError {
    pub fn into_surface(self) -> SurfaceResult {
        let message = match self {
            Self::UnknownPeer(host) => format!("Peer host '{host}' is unknown or offline"),
            Self::Unreachable(msg) => msg,
        };
        // Pre-send failure: classified as `before(Unavailable)` in `failure_classes.rs` so keyed
        // retries cleanly release `clientRequestId` instead of poisoning it as `outcome_unknown`.
        SurfaceResult::err(ErrorCode::Unavailable, "peer_unreachable", message, true)
    }
}

/// Transport abstraction for opening a Pen 2 peer stream to another `goat2-host`.
///
/// Production uses [`PenPeerDialer`] over `goat2_mesh::pen::open_service`. Integration tests can
/// inject an in-process/loopback dialer wired directly to another `Host`'s `ws::peer::peer_router`.
#[async_trait]
pub trait PeerDialer: Send + Sync + 'static {
    /// Resolve a UI device ID without accepting names or unbound identities.
    fn resolve_ui_device(&self, _device_id: &str) -> Option<String> {
        None
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError>;
    /// Whether this authenticated Pen node has a trusted device binding.
    fn is_bound_peer(&self, _node_id: &str) -> bool {
        false
    }
    fn bound_peers(&self) -> Vec<String> {
        Vec::new()
    }
    /// The device id and display name bound to an authenticated Pen node.
    fn bound_peer_identity(&self, _node_id: &str) -> Option<(String, String)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C4: `brainFence` rides on the request envelope only when set (an older peer decodes it with
    /// `deny_unknown_fields`, so it is sent only to a peer advertising
    /// remote_dispatch.brain_fence/1); a fence missing its machine, fence or bot id is a bad frame;
    /// only agent-origin writes are checked against it.
    #[test]
    fn brain_fence_is_optional_complete_advertised_and_scoped_to_agent_writes() {
        let stop = json!({"op":"stop_thread", "callerThreadId":"thr_a", "threadId":"thr_b"});
        let plain: PeerRpcRequest =
            serde_json::from_value(json!({"reqId":"r", "body": stop.clone()})).unwrap();
        assert_eq!(plain.brain_fence, None);
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("brainFence")
                .is_none()
        );
        let fence = json!({"botId":"goat", "machine":"m-a", "fence": 7});
        let fenced: PeerRpcRequest =
            serde_json::from_value(json!({"reqId":"r", "body": stop.clone(), "brainFence": fence}))
                .unwrap();
        assert_eq!(
            fenced.brain_fence,
            Some(PeerBrainFence {
                bot_id: "goat".into(),
                machine: "m-a".into(),
                fence: 7,
            })
        );
        assert_eq!(serde_json::to_value(&fenced).unwrap()["brainFence"], fence);
        for missing in ["botId", "machine", "fence"] {
            let mut partial = fence.clone();
            partial.as_object_mut().unwrap().remove(missing);
            assert!(
                serde_json::from_value::<PeerRpcRequest>(
                    json!({"reqId":"r", "body": stop.clone(), "brainFence": partial})
                )
                .is_err(),
                "{missing}"
            );
        }
        let mut extra = fence.clone();
        extra["leaseSeq"] = json!(1);
        assert!(
            serde_json::from_value::<PeerRpcRequest>(
                json!({"reqId":"r", "body": stop.clone(), "brainFence": extra})
            )
            .is_err()
        );
        assert!(
            crate::peer::MESH_CAPABILITIES
                .contains(&crate::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE)
        );
        let body = |v: Value| serde_json::from_value::<PeerRpcBody>(v).unwrap();
        for write in [
            stop,
            json!({"op":"send_thread", "callerThreadId":"a", "threadId":"b", "text":"t"}),
            json!({"op":"interrupt_thread", "callerThreadId":"a", "threadId":"b", "runId":"r"}),
            json!({"op":"launch_thread", "callerThreadId":"a", "callerRuntimeMode":"auto",
                "correlationId":"c", "workKind":"task", "title":"w"}),
            json!({"op":"deliver_origin_report", "correlationId":"c", "remoteThreadId":"t",
                "status":"completed", "summary":"s", "source":"agent"}),
            json!({"op":"organize_thread", "callerThreadId":"a", "callerRuntimeMode":"auto",
                "input": {"threadId":"b", "action":"settle", "clientRequestId":"k"}}),
            json!({"op":"cancel_thread", "callerThreadId":"a", "threadId":"b"}),
            json!({"op":"resend_thread", "callerThreadId":"a", "callerRuntimeMode":"auto",
                "threadId":"b", "choice":"resend", "clientRequestId":"k"}),
        ] {
            assert!(body(write.clone()).is_agent_write(), "{write}");
        }
        for read in [
            json!({"op":"read_thread", "callerThreadId":"a", "threadId":"b"}),
            json!({"op":"status_thread", "callerThreadId":"a", "threadId":"b"}),
            json!({"op":"wait_thread", "callerThreadId":"a", "args": {"threadId":"b", "returnReply": true}}),
            json!({"op":"ui_new_thread_options"}),
            json!({"op":"opencodex_child_sync", "linkId":"l"}),
            json!({"op":"fleet_update_report", "includeRuntimes": true}),
            json!({"op":"fleet_update_apply", "serverIds": ["local:server"], "runtimeIds": ["local:codex"]}),
        ] {
            assert!(!body(read.clone()).is_agent_write(), "{read}");
        }
    }

    /// S1b: `launch_thread` carries `botWorkKind` only when set (an older peer decodes the frame
    /// with `deny_unknown_fields`), reads a frame without it, refuses an unknown kind, and
    /// this host advertises the capability the sender checks.
    #[test]
    fn launch_thread_bot_work_kind_is_optional_closed_and_advertised() {
        let frame = |kind: Option<Value>| {
            let mut body = json!({"op":"launch_thread", "callerThreadId":"thr_a",
                "callerRuntimeMode":"auto", "correlationId":"corr", "workKind":"launch",
                "title":"Work"});
            if let Some(kind) = kind {
                body["botWorkKind"] = kind;
            }
            json!({"reqId":"r", "body": body})
        };
        let plain: PeerRpcRequest = serde_json::from_value(frame(None)).unwrap();
        assert!(
            serde_json::to_value(&plain).unwrap()["body"]
                .get("botWorkKind")
                .is_none()
        );
        let coding: PeerRpcRequest = serde_json::from_value(frame(Some(json!("coding")))).unwrap();
        match &coding.body {
            PeerRpcBody::LaunchThread { bot_work_kind, .. } => {
                assert_eq!(*bot_work_kind, Some(BotWorkKindKnown::Coding));
            }
            other => panic!("expected launch_thread, got {other:?}"),
        }
        assert_eq!(
            serde_json::to_value(&coding).unwrap()["body"]["botWorkKind"],
            json!("coding")
        );
        assert!(serde_json::from_value::<PeerRpcRequest>(frame(Some(json!("chore")))).is_err());
        // Like the other optional launch fields on this wire, null reads as absent.
        let null: PeerRpcRequest = serde_json::from_value(frame(Some(Value::Null))).unwrap();
        assert!(
            serde_json::to_value(&null).unwrap()["body"]
                .get("botWorkKind")
                .is_none()
        );
        assert!(
            crate::peer::MESH_CAPABILITIES
                .contains(&crate::peer::MESH_CAP_REMOTE_DISPATCH_BOT_WORK_KIND)
        );
    }

    /// S1 reply wait: `wait_thread` round-trips with the reply arguments, refuses unknown fields,
    /// and is advertised under its own capability (older peers never receive it).
    #[test]
    fn wait_thread_wire_round_trips_and_is_gated_by_its_capability() {
        let frame = json!({
            "reqId": "r1",
            "body": {
                "op": "wait_thread",
                "callerThreadId": "caller",
                "args": {"threadId": "t1", "timeoutMs": 5000, "afterSeq": 41, "inputId": "in_1", "returnReply": true}
            }
        });
        let parsed: PeerRpcRequest = serde_json::from_value(frame.clone()).unwrap();
        let PeerRpcBody::WaitThread {
            caller_thread_id,
            args,
        } = &parsed.body
        else {
            panic!("wait_thread body");
        };
        assert_eq!(caller_thread_id.as_str(), "caller");
        assert_eq!(args.after_seq, Some(41));
        assert_eq!(args.input_id.as_ref().map(|i| i.as_str()), Some("in_1"));
        assert!(args.reply_mode());
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
        let mut unknown = frame.clone();
        unknown["body"]["args"]["sinceSeq"] = json!(1);
        assert!(serde_json::from_value::<PeerRpcRequest>(unknown).is_err());
        assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_WAIT_REPLY));
    }

    /// A run wait (no reply arguments) is the same `wait_thread` frame with `runId` and
    /// `untilDelegatedWorkSettled`, advertised under its own capability.
    #[test]
    fn run_wait_thread_wire_round_trips_and_is_gated_by_its_capability() {
        let frame = json!({
            "reqId": "r2",
            "body": {
                "op": "wait_thread",
                "callerThreadId": "caller",
                "args": {"threadId": "t1", "timeoutMs": 5000, "runId": "run_1", "untilDelegatedWorkSettled": true}
            }
        });
        let parsed: PeerRpcRequest = serde_json::from_value(frame.clone()).unwrap();
        let PeerRpcBody::WaitThread { args, .. } = &parsed.body else {
            panic!("wait_thread body");
        };
        assert!(!args.reply_mode());
        assert_eq!(args.run_id.as_ref().map(|r| r.as_str()), Some("run_1"));
        assert_eq!(args.until_delegated_work_settled, Some(true));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
        assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_WAIT_RUN));
    }

    /// Lane AT: agent attachment ops are closed frames, classified as agent writes needing remote
    /// dispatch, and a send or launch without files carries no new field (older peers decode it).
    #[test]
    fn agent_attachment_wire_is_closed_and_absent_without_files() {
        let prepare = json!({
            "reqId": "r1",
            "body": {
                "op": "agent_attachment_prepare",
                "callerThreadId": "thr_a",
                "callerRuntimeMode": "full-access",
                "operation": {"kind": "send", "threadId": "thr_b"},
                "key": "k1",
                "manifest": [{"name": "a.png", "sizeBytes": 3, "sha256": "ab"}],
            }
        });
        let parsed: PeerRpcRequest = serde_json::from_value(prepare.clone()).unwrap();
        assert!(parsed.body.is_agent_write());
        assert_eq!(
            crate::access::required_peer_rpc_capability(&parsed.body),
            crate::peer::PeerCapability::RemoteDispatch
        );
        assert_eq!(serde_json::to_value(&parsed).unwrap(), prepare);
        let mut unknown = prepare.clone();
        unknown["body"]["operation"]["extra"] = json!(1);
        assert!(serde_json::from_value::<PeerRpcRequest>(unknown).is_err());
        let send = json!({
            "reqId": "r2",
            "body": {"op": "send_thread", "callerThreadId": "thr_a", "threadId": "thr_b", "text": "hi"}
        });
        let parsed: PeerRpcRequest = serde_json::from_value(send).unwrap();
        let wire = serde_json::to_value(&parsed).unwrap();
        assert!(wire["body"].get("grant").is_none(), "{wire}");
        assert!(wire["body"].get("attachments").is_none(), "{wire}");
        assert!(crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_REMOTE_ATTACHMENTS));
    }

    #[test]
    fn ui_patch_provider_instance_wire_is_closed() {
        let valid = json!({
            "reqId": "r1",
            "body": {
                "op": "ui_patch_provider_instance",
                "clientRequestId": "k1",
                "instanceId": "codex",
                "enabled": false,
                "codeMode": "off"
            }
        });
        assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
        for forbidden in [
            "displayName",
            "acpAgentId",
            "driver",
            "config",
            "environment",
            "binaryPath",
            "machine",
        ] {
            let mut bad = valid.clone();
            bad["body"][forbidden] = json!("x");
            assert!(
                serde_json::from_value::<PeerRpcRequest>(bad).is_err(),
                "ui_patch_provider_instance must reject {forbidden}"
            );
        }
    }

    #[test]
    fn ui_control_wire_rejects_other_commands_extra_fields_and_forwarding() {
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"stop_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}}});
        assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
        for field in ["machine", "unexpected"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
        }
        let mut invalid = valid;
        invalid["body"]["frame"]["type"] = json!("archive_thread");
        assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
        // A read mark is accepted for this host's own thread only: no machine, no other fields.
        let read = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"mark_read", "reqId":"r", "clientRequestId":"c", "threadId":"t", "seq": 4}}});
        assert!(serde_json::from_value::<PeerRpcRequest>(read.clone()).is_ok());
        for field in ["machine", "text"] {
            let mut invalid = read.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            assert!(serde_json::from_value::<PeerRpcRequest>(invalid).is_err());
        }
    }

    #[test]
    fn attachment_offer_and_chunk_wire_is_closed() {
        let offer = json!({"reqId":"r", "body":{"op":"ui_attachment_offer", "threadId":"t", "sourceId":"att_1",
            "attachment":{"type":"file", "name":"Report.pdf", "mimeType":"application/pdf", "sizeBytes": 3},
            "sha256":"ab"}});
        let parsed = serde_json::from_value::<PeerRpcRequest>(offer.clone()).unwrap();
        assert!(matches!(
            &parsed.body,
            PeerRpcBody::UiAttachmentOffer { attachment, .. } if attachment.size_bytes == 3 && attachment.kind == "file"
        ));
        // What the sender writes is what the owner reads.
        assert_eq!(serde_json::to_value(&parsed).unwrap(), offer);
        let mut extra = offer.clone();
        extra["body"]["attachment"]["path"] = json!("/etc/passwd");
        assert!(serde_json::from_value::<PeerRpcRequest>(extra).is_err());
        let mut extra = offer;
        extra["body"]["machine"] = json!({"nodeId":"x", "name":"x"});
        assert!(serde_json::from_value::<PeerRpcRequest>(extra).is_err());
        let chunk = json!({"reqId":"r", "body":{"op":"ui_attachment_chunk", "threadId":"t", "attachmentId":"att_2",
            "offset": 0, "data":"YWJj", "last": true}});
        let parsed = serde_json::from_value::<PeerRpcRequest>(chunk.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), chunk);
        let mut missing = chunk;
        missing["body"].as_object_mut().unwrap().remove("last");
        assert!(serde_json::from_value::<PeerRpcRequest>(missing).is_err());
    }

    #[test]
    fn workspace_controls_accept_only_their_closed_owner_fields() {
        for frame in [
            json!({"type":"get_thread_workspace_status", "reqId":"r", "clientRequestId":"c", "threadId":"t"}),
            json!({"type":"restore_thread_workspace", "reqId":"r", "clientRequestId":"c", "threadId":"t", "mode":"restore"}),
            json!({"type":"change_thread_workspace", "reqId":"r", "clientRequestId":"c", "threadId":"t", "workspaceStrategy":{"type":"root"}}),
            json!({"type":"handoff_worktree", "reqId":"r", "clientRequestId":"c", "threadId":"t", "branch":"topic"}),
        ] {
            let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":frame}});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok(),
                "{valid}"
            );
            for field in ["machine", "unexpected"] {
                let mut invalid = valid.clone();
                invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
                assert!(
                    serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                    "{field} on {valid}"
                );
            }
        }
    }

    #[test]
    fn remote_worktree_script_approval_carries_only_the_shown_refusal() {
        assert!(
            crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_WORKTREE_SCRIPTS)
        );
        let digest = "a".repeat(64);
        let request = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"approve_worktree_script","reqId":"r","clientRequestId":"c","threadId":"t","expectedRunId":"prep-1","expectedDigest":digest}}});
        let parsed: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
        let wire = serde_json::to_value(parsed).unwrap();
        assert_eq!(wire["body"]["frame"], request["body"]["frame"], "{wire}");
        for (key, value) in [
            ("machine", json!({"nodeId":"x","name":"X"})),
            ("projectId", json!("p")),
            ("surprise", json!(true)),
        ] {
            let mut forged = request.clone();
            forged["body"]["frame"][key] = value;
            assert!(
                serde_json::from_value::<PeerRpcRequest>(forged.clone()).is_err(),
                "{forged}"
            );
        }
        for key in ["threadId", "expectedRunId", "expectedDigest"] {
            let mut missing = request.clone();
            missing["body"]["frame"]
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(
                serde_json::from_value::<PeerRpcRequest>(missing.clone()).is_err(),
                "{missing}"
            );
        }
        let mut upper = request;
        upper["body"]["frame"]["expectedDigest"] = json!("A".repeat(64));
        assert!(serde_json::from_value::<PeerRpcRequest>(upper).is_err());
    }

    #[test]
    fn remote_remove_worktree_accepts_only_thread_target() {
        assert_eq!(
            crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_REMOVE_WORKTREE),
            cfg!(any(unix, windows))
        );
        let request = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"remove_worktree","reqId":"r","clientRequestId":"c","threadId":"t","force":true}}});
        let parsed: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
        let wire = serde_json::to_value(parsed).unwrap();
        assert!(
            serde_json::from_value::<PeerRpcRequest>(wire.clone()).is_ok(),
            "{wire}"
        );
        for (key, value) in [
            ("path", json!("/outside")),
            ("machine", json!({"nodeId":"x","name":"X"})),
            ("surprise", json!(true)),
        ] {
            let mut forged = request.clone();
            forged["body"]["frame"][key] = value;
            assert!(serde_json::from_value::<PeerRpcRequest>(forged).is_err());
        }
        let mut missing = request;
        missing["body"]["frame"]
            .as_object_mut()
            .unwrap()
            .remove("threadId");
        assert!(serde_json::from_value::<PeerRpcRequest>(missing).is_err());
    }

    #[test]
    fn phone_origin_is_optional_closed_peer_metadata() {
        let mut request = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"get_thread_workspace_status","reqId":"r","clientRequestId":"c","threadId":"t"}}});
        let old: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(old).unwrap(), request);
        request["body"]["fromPhone"] = json!(true);
        let phone: PeerRpcRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(phone).unwrap(), request);
        request["body"]["unexpected"] = json!(true);
        assert!(serde_json::from_value::<PeerRpcRequest>(request).is_err());
    }

    #[test]
    fn ui_thread_commands_are_accepted_for_this_host_s_own_thread_only() {
        // ui_thread_control.commands/1: the sending host cleared `machine`; each type keeps its own fields.
        for frame in [
            json!({"type":"change_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "runtimeMode":"full-access", "modelSelection": {"instanceId":"codex", "model":"m"}}),
            json!({"type":"edit_queued", "reqId":"r", "clientRequestId":"c", "threadId":"t", "inputId":"i", "text":"x"}),
            json!({"type":"rename_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "title":"x"}),
            json!({"type":"settle_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}),
            json!({"type":"snooze_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "snoozedUntil":"2026-12-05T00:00:00Z"}),
            json!({"type":"pin_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}),
            json!({"type":"get_turn_item", "reqId":"r", "clientRequestId":"c", "threadId":"t", "itemId":"it"}),
            json!({"type":"revert_checkpoint", "reqId":"r", "clientRequestId":"c", "threadId":"t", "turn": 1, "restoreFiles": true}),
            // ui_thread_control.more_commands/1.
            json!({"type":"reorder_pinned_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "orderKey":"a0"}),
            json!({"type":"stop_held_turn", "reqId":"r", "clientRequestId":"c", "threadId":"t", "nativeTurnId":"turn-1"}),
            json!({"type":"goal_control", "reqId":"r", "clientRequestId":"c", "threadId":"t", "action":"pause"}),
        ] {
            let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok(),
                "{valid}"
            );
            for field in ["machine", "unexpected"] {
                let mut invalid = valid.clone();
                invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
                assert!(
                    serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                    "{field} on {valid}"
                );
            }
        }
        for frame in [
            json!({"type":"merge_back","reqId":"r","clientRequestId":"c","threadId":"t","targetThreadId":"u","runId":"run"}),
            json!({"type":"memory_turn_receipt","reqId":"r","clientRequestId":"c","threadId":"t","turnId":"run"}),
        ] {
            let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":frame}});
            assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
            for field in ["machine", "caller", "unexpected"] {
                let mut invalid = valid.clone();
                invalid["body"]["frame"][field] = json!("injected");
                assert!(
                    serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn side_chat_starts_and_forks_are_closed_to_this_host_s_own_thread() {
        // ui_thread_control.side_chat_fork/1: the sending host cleared `machine`.
        let side = json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "title":"Side 1", "sideChatOf":"t"});
        let fork = json!({"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t", "title":"x", "worktree": {"includeUncommitted": true}});
        for frame in [side.clone(), fork.clone()] {
            let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
            let parsed = serde_json::from_value::<PeerRpcRequest>(valid.clone());
            assert!(parsed.is_ok(), "{valid}: {parsed:?}");
            // Never another machine, an agent's child fork (parent) or launch fields (model, folder, text).
            for field in [
                "machine",
                "parent",
                "capabilities",
                "modelSelection",
                "cwd",
                "text",
                "projectId",
                "unexpected",
            ] {
                let mut invalid = valid.clone();
                invalid["body"]["frame"][field] = json!("x");
                assert!(
                    serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                    "{field} on {valid}"
                );
            }
        }
        let fork_plain = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame":{"type":"fork_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"}}});
        assert!(serde_json::from_value::<PeerRpcRequest>(fork_plain).is_ok());
        // A start without sideChatOf (a launch) or of another kind is not a UI command.
        for start in [
            json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "title":"x"}),
            json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"bot", "sideChatOf":"t"}),
        ] {
            let frame = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": start}});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(frame.clone()).is_err(),
                "{frame}"
            );
        }
    }

    #[test]
    fn a_secret_answer_is_closed_and_its_value_never_reaches_an_error() {
        // ui_thread_control.secret_answers/1: the sending host cleared `machine`.
        let frame = json!({"type":"answer_secret_request", "reqId":"r", "clientRequestId":"c", "threadId":"t",
            "requestId":"q", "answer": {"type":"save", "secret":"CANARY-SECRET-VALUE"}});
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
        assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
        for field in ["machine", "unexpected", "CANARY-SECRET-FIELD"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            let error = serde_json::from_value::<PeerRpcRequest>(invalid)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("CANARY"), "{field}: {error}");
        }
        // A malformed answer (the secret where the answer object belongs, or a wrong field type)
        // is refused without quoting it.
        for answer in [
            json!("CANARY-SECRET-VALUE"),
            json!({"type":"save", "secret": ["CANARY-SECRET-VALUE"]}),
            json!({"type":"CANARY-SECRET-VALUE"}),
        ] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"]["answer"] = answer;
            let error = serde_json::from_value::<PeerRpcRequest>(invalid)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("CANARY"), "{error}");
        }
    }

    #[test]
    fn handoff_take_over_and_cua_stop_resume_peer_rpc_frames_are_closed() {
        for frame in [
            json!({"type":"handoff_take_over", "reqId":"r1", "clientRequestId":"c1", "threadId":"t1", "requestId":"h1"}),
            json!({"type":"stop_computer_use", "reqId":"r2", "clientRequestId":"c2", "reason":"Remote stop"}),
            json!({"type":"stop_computer_use", "reqId":"r3", "clientRequestId":"c3"}),
            json!({"type":"resume_computer_use", "reqId":"r4", "clientRequestId":"c4"}),
        ] {
            let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok(),
                "peer RPC must accept {valid}"
            );
            for field in ["machine", "unexpected"] {
                let mut invalid = valid.clone();
                invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
                assert!(
                    serde_json::from_value::<PeerRpcRequest>(invalid).is_err(),
                    "peer RPC must reject {field} on {valid}"
                );
            }
        }
    }

    #[test]
    fn an_mcp_app_request_is_closed_and_never_quotes_its_arguments() {
        // ui_thread_control.mcp_apps/1: the sending host cleared `machine`.
        let frame = json!({"type":"mcp_app_request", "reqId":"r", "clientRequestId":"c", "threadId":"t",
            "itemId":"i", "request": {"op":"call_tool", "name":"n", "arguments": {"k":"CANARY-ARG"}}});
        let valid = json!({"reqId":"r", "body":{"op":"ui_thread_control", "frame": frame}});
        assert!(serde_json::from_value::<PeerRpcRequest>(valid.clone()).is_ok());
        for field in ["machine", "unexpected"] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"][field] = json!({"nodeId":"x", "name":"x"});
            let error = serde_json::from_value::<PeerRpcRequest>(invalid)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("CANARY"), "{field}: {error}");
        }
        for request in [
            json!({"op":"call_tool", "name":"n", "arguments": ["CANARY-ARG"]}),
            json!({"op":"CANARY-ARG"}),
            json!({"op":"call_tool", "name":"n", "arguments": {}, "CANARY-FIELD": "CANARY-ARG"}),
        ] {
            let mut invalid = valid.clone();
            invalid["body"]["frame"]["request"] = request;
            let error = serde_json::from_value::<PeerRpcRequest>(invalid)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("CANARY"), "{error}");
        }
    }

    #[test]
    fn remote_send_input_round_trips_all_serializable_fields_and_rejects_unknown_fields() {
        use goat2_contracts::{
            ChatAttachment, ChatAttachmentType, ClientFrame, ComposerContextRecord, MachineRef,
            ReplyModelOverride,
        };

        for mode in [InputMode::Followup, InputMode::Steer] {
            // Exhaustive struct-variant literal: any new field added to `ClientFrame::SendInput`
            // fails to compile here until explicitly populated and allowed (or documented as
            // intentionally excluded) in `deserialize_ui_thread_control`.
            let frame = ClientFrame::SendInput {
                req_id: "r-send".into(),
                client_request_id: "c-send".into(),
                thread_id: ThreadId::new("thr_remote"),
                machine: None,
                text: "please check @thread and run on override".into(),
                mode: mode.clone(),
                attachments: Some(vec![ChatAttachment {
                    kind: ChatAttachmentType::File,
                    id: "att_1".into(),
                    name: "notes.md".into(),
                    mime_type: "text/markdown".into(),
                    size_bytes: 42,
                    blob: None,
                }]),
                workspace_strategy: Some(WorkspaceStrategy::Root { branch: None }),
                context_records: Some(vec![
                    ComposerContextRecord::Thread {
                        mention_id: "m_thread".into(),
                        thread_id: "thr_other".into(),
                        title: Some("Other thread".into()),
                        machine: Some(MachineRef {
                            node_id: "mbp-hub".into(),
                            name: "jun's MacBook Pro".into(),
                        }),
                    },
                    ComposerContextRecord::Tab {
                        mention_id: "m_tab".into(),
                        tab_id: "tab_1".into(),
                        title: Some("Issue #4450".into()),
                        url: Some("https://github.com/goat-si/goat/issues/4450".into()),
                        environment_id: None,
                        browser_instance_id: None,
                    },
                    ComposerContextRecord::App {
                        mention_id: "m_app".into(),
                        app_bundle_id: "com.apple.Terminal".into(),
                        name: Some("Terminal".into()),
                    },
                    ComposerContextRecord::Window {
                        mention_id: "m_win".into(),
                        app_bundle_id: "com.apple.Terminal".into(),
                        window_id: "win_1".into(),
                        app_name: Some("Terminal".into()),
                        window_title: Some("zsh".into()),
                    },
                ]),
                model_override: Some(Box::new(ReplyModelOverride {
                    selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "gpt-6.1-terra".into(),
                        options: None,
                    },
                    consent: None,
                })),
            };
            let request = PeerRpcRequest::new(
                "rpc-send-1",
                PeerRpcBody::UiThreadControl {
                    frame,
                    from_phone: false,
                },
            );
            let wire = serde_json::to_value(&request).expect("serialize PeerRpcRequest");
            assert!(
                wire["body"]["frame"].get("contextRecords").is_some(),
                "wire frame must carry contextRecords: {wire}"
            );
            assert!(
                wire["body"]["frame"].get("modelOverride").is_some(),
                "wire frame must carry modelOverride: {wire}"
            );
            let decoded: PeerRpcRequest = serde_json::from_value(wire.clone())
                .unwrap_or_else(|e| panic!("deserialize send_input ({mode:?}) failed: {e}"));
            match decoded.body {
                PeerRpcBody::UiThreadControl {
                    frame:
                        ClientFrame::SendInput {
                            mode: got_mode,
                            context_records,
                            model_override,
                            machine,
                            ..
                        },
                    ..
                } => {
                    assert_eq!(got_mode, mode);
                    assert!(machine.is_none());
                    assert_eq!(context_records.as_ref().map(Vec::len), Some(4));
                    assert_eq!(
                        model_override
                            .as_ref()
                            .map(|ov| ov.selection.model.as_str()),
                        Some("gpt-6.1-terra")
                    );
                }
                other => panic!("expected UiThreadControl(SendInput), got {other:?}"),
            }

            // Fail-closed: `machine` and any unknown/unauthorized field must still be rejected.
            for (field, val) in [
                ("machine", json!({"nodeId":"x", "name":"X"})),
                ("bogusField", json!("nope")),
            ] {
                let mut invalid = wire.clone();
                invalid["body"]["frame"][field] = val;
                let err = serde_json::from_value::<PeerRpcRequest>(invalid)
                    .unwrap_err()
                    .to_string();
                assert!(
                    err.contains("unknown UI command field"),
                    "expected fail-closed unknown field error for {field}, got: {err}"
                );
            }
        }
    }
}

#[cfg(test)]
mod review_hunk_rpc_compat_tests {
    use super::PeerRpcBody;
    use serde::Deserialize;
    use serde_json::{Value, json};

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
    enum OldRpc {
        UiThreadPanel { frame: Value },
    }

    #[test]
    fn old_peer_gets_the_original_shape_and_opt_in_is_explicit() {
        let request = json!({"op":"ui_thread_panel","frame":{"type":"pull_request_timeline","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","pullRequest":{"host":"github.com","repository":"a/b","number":1}}});
        let parsed: PeerRpcBody = serde_json::from_value(request.clone()).unwrap();
        let encoded = serde_json::to_value(parsed).unwrap();
        assert_eq!(encoded, request);
        let OldRpc::UiThreadPanel { frame } =
            serde_json::from_value::<OldRpc>(encoded.clone()).unwrap();
        assert_eq!(frame["type"], "pull_request_timeline");
        let mut opted = encoded;
        opted["includeReviewHunks"] = json!(true);
        assert!(serde_json::from_value::<OldRpc>(opted.clone()).is_err());
        assert!(serde_json::from_value::<PeerRpcBody>(opted).is_ok());
    }

    #[test]
    fn deployment_panel_frames_are_opted_in_and_remain_thread_scoped() {
        assert!(
            crate::peer::MESH_CAPABILITIES
                .contains(&crate::peer::MESH_CAP_UI_REMOTE_PR_DEPLOYMENTS)
        );
        for input in [
            None,
            Some(
                json!({"action":"approve-deployment","headSha":"a".repeat(40),"runId":7,"environmentIds":[4]}),
            ),
            Some(
                json!({"action":"reject-deployment","headSha":"a".repeat(40),"runId":7,"environmentIds":[4]}),
            ),
        ] {
            let mut frame = json!({"type":if input.is_some() { "pull_request_run_action" } else { "pull_request_deployments" },"reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
            if let Some(input) = input {
                frame["input"] = input;
            }
            let request = json!({"op":"ui_thread_panel","frame":frame});
            assert!(serde_json::from_value::<PeerRpcBody>(request.clone()).is_ok());
            let mut escaped = request.clone();
            escaped["frame"]["machine"] = json!({"nodeId":"third","name":"third"});
            assert!(serde_json::from_value::<PeerRpcBody>(escaped).is_err());
            let mut unscoped = request;
            unscoped["frame"]
                .as_object_mut()
                .unwrap()
                .remove("threadId");
            assert!(serde_json::from_value::<PeerRpcBody>(unscoped).is_err());
        }
    }
}

#[cfg(test)]
mod artifact_control_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn artifact_control_is_closed_and_cannot_name_a_machine() {
        let examples = [
            json!({"type":"artifact_list"}),
            json!({"type":"artifact_get","artifactId":"art_00000000000000000000000000000000"}),
            json!({"type":"artifact_read_text","artifactId":"art_00000000000000000000000000000000"}),
            json!({"type":"artifact_create","title":"a","kind":"html","text":"x"}),
            json!({"type":"artifact_promote","threadId":"t","path":"a"}),
            json!({"type":"artifact_restore","artifactId":"art_00000000000000000000000000000000","version":1,"expectedVersion":1}),
        ];
        for mut frame in examples {
            frame["reqId"] = json!("r");
            frame["clientRequestId"] = json!("c");
            let request =
                |frame| json!({"reqId":"r","body":{"op":"ui_thread_control","frame":frame}});
            assert!(
                serde_json::from_value::<PeerRpcRequest>(request(frame.clone())).is_ok(),
                "{frame}"
            );
            frame["machine"] = json!({"nodeId":"peer","name":"Peer"});
            assert!(serde_json::from_value::<PeerRpcRequest>(request(frame)).is_err());
        }
        assert!(
            crate::peer::MESH_CAPABILITIES.contains(&crate::peer::MESH_CAP_UI_THREAD_ARTIFACTS)
        );
    }
}
