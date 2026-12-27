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

/// The sending machine's answer to [PeerRpcBody::BrainFenceConfirm], from a fresh quorum check of
/// its own fence in its Pool record (#6312). A refusal that is not a verdict (another machine's
/// fence, no quorum, the Pool off) comes back as an RPC error instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "verdict",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum BrainFenceConfirmation {
    /// The fence is the live lease with the check margin to spare: `remaining_ms` of it is left,
    /// counted on the answering machine from the moment it answered.
    Live { remaining_ms: u64 },
    /// The record does not confirm the fence; `holder` holds the brain now, if anyone does.
    Fenced { holder: Option<String> },
}

mod board;
mod bot_exchange;
pub use bot_exchange::*;
mod body;
mod outdated;
mod validation;
mod vault;
pub use board::*;
pub use outdated::outdated_if_bad_frame;
pub use vault::*;
/// Keep requests and replies comfortably below the peer transport's 8 MiB frame cap.
pub const FLEET_HUB_MAX_BYTES: usize = 2 * 1024 * 1024;

pub fn valid_hub_request(value: &Value) -> bool {
    // The coordinator owns the closed set of kinds and their fields. A client
    // frame must never be accepted here, even with a Hub kind added to it.
    value.get("type").is_none()
        && value
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| {
                !kind.is_empty()
                    && kind.len() <= 64
                    && kind.bytes().all(|c| c.is_ascii_lowercase() || c == b'_')
            })
        && serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= FLEET_HUB_MAX_BYTES)
}

/// A Fleet Hub reply fits [FLEET_HUB_MAX_BYTES].
pub fn hub_reply_bounded(value: &Value) -> bool {
    serde_json::to_vec(value).is_ok_and(|b| b.len() <= FLEET_HUB_MAX_BYTES)
}

/// A non-empty string field with no surrounding whitespace (Fleet Hub scope facts).
pub fn hub_text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty() && *s == s.trim())
}
pub use body::{EnvelopeDevice, PeerRpcBody, envelope_device};
use validation::deserialize_ui_thread_control;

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

/// `opencodex_child_link` off `/mesh/rpc`: no Pen session proved the caller's key, so it is refused whoever asks.
pub fn child_link_off_socket() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "not_pen_member",
        "Only a bound Pen member of this machine, asking over its own Pen session, may link it to OpenCodex",
        false,
    )
}

/// Stands in for text the receiving chat may not get.
pub const WITHHELD: &str = "Its text was left out because it may hold Google Workspace data that this chat's AI account may not receive. Open that chat to read it.";

impl PeerRpcBody {
    /// Build a replica for this receiver. Version 1 closes the profile to unknown fields,
    /// so omit the work machine unless the receiver explicitly supports it.
    pub fn pool_replica_push(
        source: &goat2_contracts::pool_replica::PoolReplica,
        capabilities: &[String],
    ) -> Option<Self> {
        let has = |name: &str| capabilities.iter().any(|cap| cap == name);
        if !has(crate::peer::MESH_CAP_POOL_REPLICA) {
            return None;
        }
        let mut replica = Box::new(source.clone());
        if !has(crate::peer::MESH_CAP_POOL_REPLICA_WORK_MACHINE) {
            replica.profile.default_work_machine_id = None;
        }
        Some(Self::PoolReplicaPush { replica })
    }

    /// The thread of the sending machine whose words this request carries. Requests that only name
    /// things, and a person's own, carry none.
    pub fn sends_text_of(&self) -> Option<&ThreadId> {
        match self {
            Self::DeliverOriginReport {
                remote_thread_id, ..
            } => Some(remote_thread_id),
            Self::LaunchThread {
                caller_thread_id, ..
            }
            | Self::SendThread {
                caller_thread_id, ..
            }
            | Self::AgentAttachmentPrepare {
                caller_thread_id, ..
            }
            | Self::ArtifactPutBegin {
                caller_thread_id, ..
            }
            | Self::QueueWrite {
                caller_thread_id, ..
            }
            | Self::SurfaceWrite {
                caller_thread_id, ..
            }
            | Self::OrganizeThread {
                caller_thread_id, ..
            }
            | Self::DecisionAnswer {
                caller_thread_id, ..
            } => Some(caller_thread_id),
            Self::BoardCall {
                caller_thread_id,
                call: BoardPeerCall::Post(_) | BoardPeerCall::PlanUpdate(_),
            } => Some(caller_thread_id),
            _ => None,
        }
    }

    /// Puts `notice` in place of a report's text and files. False for any other request.
    pub fn withhold_report_text(&mut self, notice: &str) -> bool {
        let Self::DeliverOriginReport {
            summary,
            grant,
            attachments,
            ..
        } = self
        else {
            return false;
        };
        *summary = notice.to_owned();
        *grant = None;
        attachments.clear();
        true
    }

    /// An agent's request that is answered with what threads of the receiving machine said.
    pub fn reads_thread_text(&self) -> bool {
        matches!(
            self,
            Self::ReadThread { .. }
                | Self::ReadThreadOptions { .. }
                | Self::ListThreads { .. }
                | Self::StatusThread { .. }
                | Self::WaitThread { .. }
                | Self::QueueRead { .. }
                | Self::SurfaceRead { .. }
                | Self::DecisionList { .. }
                | Self::DecisionRead { .. }
                | Self::PackHandoff { .. }
                | Self::ArtifactOpen { .. }
                | Self::BoardCall { .. }
        )
    }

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
            | Self::ForceStopThread { .. }
            | Self::PackHandoff { .. }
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
            // A board call is scoped by the board's membership and the receiver's launch binding,
            // and a push wake is host-origin with its own Hub authority generation: neither is the
            // Pool main bot's dispatch, so neither carries the brain fence.
            Self::BoardCall { .. } | Self::BoardPushWake { .. } => false,
            // The end of a request and a person's stop, told by the host itself.
            Self::BotExchangeResult { .. } | Self::BotExchangeStop { .. } => false,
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
            | Self::UiPatchProviderAccounts { .. }
            | Self::UiProviderFlow { .. }
            | Self::OpencodexChildSync { .. }
            | Self::OpencodexChildLink { .. }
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
            // Metadata, or a sealed send that the owner's own rules decide: never a bot's dispatch.
            | Self::VaultPeer { .. }
            // The Pool's replication between hosts: the receiver checks the replica's own fence
            // (`PoolReplica::fence`) against its Pool record before it writes anything.
            | Self::PoolReplicaPush { .. }
            | Self::FleetHub { .. }
            // A receiver asks the sending machine to confirm its own brain fence: a read.
            | Self::BrainFenceConfirm { .. }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<goat2_contracts::ChatAttachment>>,
}

fn default_true() -> bool {
    true
}

/// Raw bytes in one [PeerRpcBody::UiAttachmentChunk] (1 MiB; about 1.4 MB as base64, under the 8 MiB cap).
pub const REMOTE_ATTACHMENT_CHUNK_BYTES: usize = 1024 * 1024;
/// Most bytes one [PeerRpcBody::UiAssetRead] asks for (under the peer frame limit after base64).
pub const REMOTE_ASSET_CHUNK_BYTES: u32 = 1024 * 1024;
/// Most bytes one [PeerRpcBody::ArtifactRead] or [PeerRpcBody::ArtifactPutChunk] carries.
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
    /// A refusal means no update ran. An unreadable success can still mean the server restarted.
    pub fn fleet_answer(self) -> Result<Option<Value>, String> {
        if self.ok {
            Ok(self.value)
        } else {
            Err(self.error.map_or_else(|| "no reason".into(), |e| e.message))
        }
    }

    pub fn fleet_result<T: Serialize>(result: Result<T, String>) -> SurfaceResult {
        match result {
            Ok(answer) => match serde_json::to_value(answer) {
                Ok(value) => SurfaceResult::ok(value),
                Err(err) => {
                    SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false)
                }
            },
            Err(why) => SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", why, false),
        }
    }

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

/// Whether a machine's card link runs on a direct LAN or Tailscale path now (P15-9): a hint a relayed remote
/// thread view follows to open a direct candidate. `epoch` grows each time the link moves onto a direct path.
/// The hint authorizes nothing: a candidate is adopted only on its own confirmed path and binding checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirectPathHint {
    pub epoch: u64,
    pub direct: bool,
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
    /// As [PeerDialer::open_rpc_stream], with the Pen path the stream's session won when the dialer can tell
    /// (None: unknown, never taken for direct).
    async fn open_rpc_stream_with_path(
        &self,
        host: &str,
    ) -> Result<(OpenedPeerStream, Option<goat2_mesh::pen::PathWatch>), RemoteDialError> {
        self.open_rpc_stream(host)
            .await
            .map(|opened| (opened, None))
    }
    /// A stream to `host` over a direct LAN or Tailscale path only, with its path; never a relayed one. None when
    /// no direct path answers or the dialer cannot open one (the default).
    async fn open_rpc_stream_direct(
        &self,
        _host: &str,
    ) -> Option<(OpenedPeerStream, goat2_mesh::pen::PathWatch)> {
        None
    }
    /// The [DirectPathHint] of `host`'s card link; None when the dialer cannot tell (the default).
    fn direct_path_hint(
        &self,
        _host: &str,
    ) -> Option<tokio::sync::watch::Receiver<DirectPathHint>> {
        None
    }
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
mod artifact_control_tests;
#[cfg(test)]
mod review_hunk_rpc_compat_tests;
#[cfg(test)]
mod tests;
