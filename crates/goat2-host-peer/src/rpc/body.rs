//! Peer RPC operation wire variants.

use super::*;

/// The phone a sealed secret frame came from. The sending host fills it from its own phone list and never
/// from the client's frame. The owner does not know that phone and relies on the sending host for its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvelopeDevice {
    pub id: String,
    /// Ed25519, 43 base64url characters.
    pub sign_pub: String,
    /// Machines between the person's own host and this one. The owner accepts 0 only.
    pub proxied_hop: u8,
}

impl EnvelopeDevice {
    /// Phone ids are 26 characters. The owner keeps this one for good, so a peer cannot send a long one.
    const MAX_ID_LEN: usize = 64;

    fn is_well_formed(&self) -> bool {
        (1..=Self::MAX_ID_LEN).contains(&self.id.len())
            && self.id.bytes().all(|b| b.is_ascii_alphanumeric())
            && self.sign_pub.len() == 43
    }
}

/// The device of a sealed secret frame, None for any other frame. Err: a sealed frame without a
/// well-formed device, or another frame with one.
pub fn envelope_device<'a>(
    frame: &goat2_contracts::ClientFrame,
    device: Option<&'a EnvelopeDevice>,
) -> Result<Option<&'a EnvelopeDevice>, &'static str> {
    let sealed = crate::thread_commands::forwarded_kind(frame)
        == Some(crate::thread_commands::ThreadCommandKind::SecretEnvelope);
    if sealed == device.is_some() && device.is_none_or(EnvelopeDevice::is_well_formed) {
        Ok(device)
    } else {
        Err("the sending device does not belong to this command")
    }
}

/// Peer RPC operation variants.
/// Wire enum: variants are built once per RPC and serialized, so their size difference is harmless.
// discipline-allow: suppression-reason wire enum is constructed once and serialized, so size is harmless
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
        /// Present for the two sealed secret frames and for no other ([envelope_device]). A peer without
        /// [crate::peer::MESH_CAP_UI_SECRET_ENVELOPES] refuses the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<Box<EnvelopeDevice>>,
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
    /// One change to this machine's account settings from another machine
    /// ([crate::peer::MESH_CAP_MULTI_ACCOUNT_SETTINGS]). This machine applies it to its present settings, so
    /// edits from several machines never undo each other. Sent only to a peer with the capability, since an
    /// older one refuses the operation. Requires [crate::peer::PeerCapability::ManageSettings] (full peers only),
    /// and move_threads [crate::peer::PeerCapability::ControlThreads].
    UiPatchProviderAccounts {
        client_request_id: String,
        driver: String,
        edit: goat2_contracts::ProviderAccountEdit,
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
    /// The Home asks this machine to attach, detach or report its OpenCodex Child link over Pen 2
    /// ([crate::peer::MESH_CAP_OPENCODEX_CHILD_LINK]): a supervised `goat2-pen forward` to the asking machine itself
    /// and `ocx-child attach` with the link's data key on stdin. Closed actions only; needs
    /// [crate::peer::PeerCapability::RemoteUpdate] (full peers only), and the handler also requires the asker to be a
    /// bound Pen member of this machine. The attach carries the one credential that crosses Pen 2 (see
    /// [goat2_contracts::opencodex_child_link]); the answer is a [goat2_contracts::opencodex_child_link::OpenCodexChildLinkStatus].
    OpencodexChildLink {
        request: goat2_contracts::opencodex_child_link::OpenCodexChildLinkRequest,
    },
    /// Another machine's Update dialog asks this machine for its own update check
    /// ([crate::peer::MESH_CAP_FLEET_UPDATE_REPORT], #4264). Read-only; needs
    /// [crate::peer::PeerCapability::RemoteUpdate] (full peers only). The answer is a
    /// [goat2_contracts::FleetUpdateCheckResult] of this machine (rows keyed `local`), `checkingMore` while its
    /// runtime probe still runs.
    FleetUpdateReport {
        /// Only sent to a peer advertising MESH_CAP_FLEET_UPDATE_HUB. Older peers reject unknown fields.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fleet: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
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
        /// Only sent to a peer advertising MESH_CAP_FLEET_UPDATE_HUB. Older peers reject unknown fields.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fleet: bool,
        #[serde(default)]
        server_ids: Vec<String>,
        #[serde(default)]
        runtime_ids: Vec<String>,
        /// A person's "Force update now" (#4750): run the rows even while threads work on this machine.
        /// Absent (and from askers before it): the rows wait while threads work here.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// A person's attachment for one of the receiving host's threads ([crate::peer::MESH_CAP_UI_ATTACHMENTS]) or a new remote start (`thread_id: None`, [crate::peer::MESH_CAP_UI_START_ATTACHMENTS]).
    UiAttachmentOffer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<ThreadId>,
        source_id: String,
        attachment: UiAttachmentMeta,
        sha256: String,
    },
    /// Next bytes of an offered attachment, in order, at most [REMOTE_ATTACHMENT_CHUNK_BYTES] each (`last` answers [UiAttachmentStored]).
    UiAttachmentChunk {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<ThreadId>,
        attachment_id: String,
        offset: u64,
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
        /// The launch named no account: the receiver chooses one of this provider's, for the model of the selection
        /// above. Sent only to a peer with [crate::peer::MESH_CAP_MULTI_ACCOUNT_SETTINGS].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_selector: Option<goat2_contracts::AccountSelector>,
        #[serde(default)]
        runtime_mode: Option<RuntimeMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
        /// Workspace strategy for the new thread. `repoUrl` / `githubRepo` on
        /// `WorkspaceStrategy::Worktree` is sent only to a peer advertising
        /// [crate::peer::MESH_CAP_REMOTE_REPO_BOOTSTRAP].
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
        /// The sender launched this from one of its person's own threads with every personal
        /// capability and no requested restriction (not a bot, worker, side chat, fork, launched
        /// thread or outside MCP client). The receiver records it with the origin binding; only
        /// then may the person's own composer `@mention`s reach the launched thread. Sent only to a
        /// peer with [crate::peer::MESH_CAP_REMOTE_DISPATCH_PERSONAL_ORIGIN]; absent = false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        personal_origin: bool,
        /// The launching run is full-access through its whole lineage, with no outside channel and
        /// no untrusted bot behind it. The receiver records it with the origin binding; only then
        /// does the launched full-access thread use apps without the per-app card. Sent only to a
        /// peer with [crate::peer::MESH_CAP_REMOTE_DISPATCH_INSIDE_ORIGIN]; absent = false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        inside_origin: bool,
        /// The grant the first input's files were staged under (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<String>,
        /// The owner's staged uploads for the first input (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<goat2_contracts::ChatAttachment>,
        /// Where the launching run stands in a bot-to-bot exchange (MESH_CAP_BOT_EXCHANGE only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exchange: Option<Box<crate::rpc::PeerExchange>>,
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
        /// As on `LaunchThread`, for the run that sends this message. Sent only to a peer with
        /// [crate::peer::MESH_CAP_REMOTE_DISPATCH_INSIDE_ORIGIN]; absent = false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        inside_origin: bool,
        /// The grant the files were uploaded under (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<String>,
        /// The owner's uploads of the thread for this message (MESH_CAP_REMOTE_ATTACHMENTS only).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<goat2_contracts::ChatAttachment>,
        /// Its place in a bot-to-bot exchange (MESH_CAP_BOT_EXCHANGE only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exchange: Option<Box<crate::rpc::PeerExchange>>,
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
    /// Hard-kill force stop of a thread on this peer (`P15-6` `thread.force_stop` with `host`):
    /// stops the named run, holds queued input, and tears down the wedged engine process.
    ForceStopThread {
        caller_thread_id: ThreadId,
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<goat2_contracts::RunId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caller_runtime_mode: Option<RuntimeMode>,
    },
    /// Cross-machine worktree pack handoff over Pen 2 (`P15-PR6`): `PackOffer::chunk` ->
    /// `HandoffStaging` -> `restore_pack`.
    PackHandoff {
        caller_thread_id: ThreadId,
        action: String,
        handoff_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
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
        /// Where the run that writes a schedule stands in a bot-to-bot exchange (MESH_CAP_BOT_EXCHANGE only).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exchange: Option<Box<crate::rpc::PeerExchange>>,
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
    /// A machine that received an agent write under this machine's brain fence, and is outside
    /// this machine's Pool record, asks it to confirm the fence now (#6312). Answered with a
    /// [crate::rpc::BrainFenceConfirmation] for this machine's own fence only. Sent only to a peer
    /// that advertises [crate::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE_CONFIRM].
    BrainFenceConfirm {
        fence: PeerBrainFence,
    },
    /// The end of a request the receiver sent in a bot-to-bot exchange. Taken only for a request it sent to the asker's
    /// machine. Sent only to a peer that advertises [crate::peer::MESH_CAP_BOT_EXCHANGE].
    BotExchangeResult {
        result: Box<crate::rpc::PeerExchangeResult>,
    },
    /// A person stopped a bot-to-bot exchange the asker passed work of to the receiver. The receiver ends that work, passes
    /// the stop on, and answers with a [crate::rpc::PeerExchangeStopAck]. An exchange it does not know yet is marked, so a
    /// message that arrives later is refused.
    BotExchangeStop {
        exchange_id: String,
    },
    /// A bounded Hub operation. Its typed payload belongs to the bot coordinator,
    /// never to the client command router.
    FleetHub {
        #[serde(deserialize_with = "validation::hub_version")]
        v: u8,
        #[serde(deserialize_with = "validation::hub_scope")]
        scope: String,
        #[serde(deserialize_with = "validation::hub_request")]
        request: Value,
    },
    /// A board tool call by a thread this machine launched on the asker ([crate::peer::MESH_CAP_BOARD]),
    /// on a board of one of the receiver's threads. The receiver checks its dispatch ledger binds
    /// `callerThreadId` to the Pen-proved asker, then runs the call as that thread (the board checks
    /// membership). Sent only to a peer that advertises [crate::peer::MESH_CAP_BOARD].
    BoardCall {
        caller_thread_id: ThreadId,
        call: BoardPeerCall,
    },
    /// Vault metadata for one site, or a one-time sealed send, asked of the machine that has the item
    /// ([crate::peer::MESH_CAP_REMOTE_VAULT]). Needs [crate::peer::PeerCapability::ControlThreads] (full peers only).
    VaultPeer {
        call: VaultPeerCall,
    },
    /// The board owner's machine wakes one of the receiver's threads it launched
    /// ([crate::peer::MESH_CAP_BOARD]). The receiver records the wake before it answers, so a resend
    /// is answered without a second wake. Sent only to a peer that advertises [crate::peer::MESH_CAP_BOARD].
    BoardPushWake {
        wake: BoardPushWake,
    },
}

#[cfg(test)]
mod fleet_tests {
    use super::*;
    #[test]
    fn fleet_flags_round_trip_and_false_is_omitted_for_old_peers() {
        for mut old in [
            serde_json::json!({"op":"fleet_update_report","includeRuntimes":true}),
            serde_json::json!({"op":"fleet_update_apply","serverIds":[],"runtimeIds":[]}),
        ] {
            let body: PeerRpcBody = serde_json::from_value(old.clone()).unwrap();
            assert_eq!(serde_json::to_value(body).unwrap(), old);
            old["fleet"] = true.into();
            old["force"] = true.into();
            let body: PeerRpcBody = serde_json::from_value(old.clone()).unwrap();
            assert_eq!(serde_json::to_value(body).unwrap(), old);
        }
    }
}
