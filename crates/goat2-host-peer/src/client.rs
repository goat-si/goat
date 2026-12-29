//! The calling side of `/mesh/rpc`: a client on one open peer stream, what the peer's hello says it supports, and the
//! stamp its agent writes carry. Moved out of goat2-host-core, which re-exports each item at its old path
//! (`goat2_host::mcp::remote_dispatch::*`).

use std::time::Duration;

use goat2_contracts::MachineRef;
use goat2_host_api::{ErrorCode, SurfaceResult};
use tokio_tungstenite::WebSocketStream;

use crate::peer::PeerIo;
use crate::rpc::PeerBrainFence;

mod handshake;
mod outdated;
mod round_trip;

pub use handshake::open_peer_rpc;
pub use round_trip::{
    rpc_round_trip, rpc_round_trip_with_id, send_peer_rpc, send_peer_rpc_releasing,
};

/// Whether a thread of this machine may hold Google Workspace data.
pub type HoldsWorkspaceData =
    std::sync::Arc<dyn Fn(&goat2_contracts::ThreadId) -> bool + Send + Sync>;

/// An authenticated, handshaked `/mesh/rpc` client socket bound to a single overall deadline.
pub struct PeerRpcClient {
    /// Unset: every thread counts as holding such data, so its text is not sent.
    pub workspace_data: Option<HoldsWorkspaceData>,
    pub socket: WebSocketStream<PeerIo>,
    pub peer_node_id: String,
    pub peer_device_id: String,
    /// What the peer's hello advertised ([PeerRpcClient::supports]).
    pub capabilities: Vec<String>,
    pub peer_machine: MachineRef,
    pub peer_name: String,
    pub supports_lineage: bool,
    pub supports_session_caps: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_DISPATCH_BOT_WORK_KIND].
    pub supports_bot_work_kind: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_DISPATCH_PERSONAL_ORIGIN].
    pub supports_personal_origin: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_DISPATCH_INSIDE_ORIGIN].
    pub supports_inside_origin: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE].
    pub supports_brain_fence: bool,
    /// What an agent-origin write on this stream carries of the Pool's brain ([BrainStamp]).
    pub brain: BrainStamp,
    pub supports_interaction_mode: bool,
    pub supports_send_mode: bool,
    pub supports_remote_stop: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_CANCEL].
    pub supports_remote_cancel: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_ORGANIZE].
    pub supports_remote_organize: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_RESEND].
    pub supports_remote_resend: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_DECISIONS].
    pub supports_remote_decisions: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_DIAGNOSTICS].
    pub supports_remote_diagnostics: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_REPO_BOOTSTRAP].
    pub supports_remote_repo_bootstrap: bool,
    /// Peer advertises [crate::peer::MESH_CAP_WORKSPACE_SNAPSHOT].
    pub supports_workspace_snapshot: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_LIST_CLIENT_REQUEST_ID].
    pub supports_remote_list_client_request_id: bool,
    pub supports_ui_start: bool,
    pub supports_ui_start_interaction: bool,
    pub supports_ui_new_thread_options: bool,
    pub supports_ui_list_refs: bool,
    pub supports_ui_thread_control: bool,
    pub supports_ui_thread_artifacts: bool,
    pub supports_ui_remote_panels: bool,
    pub supports_ui_review_hunks: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_PR_WORKTREE].
    pub supports_ui_issue_get: bool,
    pub supports_ui_issue_comments: bool,
    pub supports_ui_issue_search: bool,
    pub supports_ui_issue_write: bool,
    pub supports_ui_remote_pr_worktree: bool,
    /// Peer accepts deployment reads and review actions.
    pub supports_ui_remote_pr_deployments: bool,
    pub supports_ui_remote_pr_templates: bool,
    pub supports_ui_remote_repository_parent: bool,
    pub supports_ui_remote_create_pr_fork: bool,
    pub supports_ui_remote_settings: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_ADD_PROJECT] (lane RP).
    pub supports_ui_remote_add_project: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_PROJECTS] (its project list as a feed).
    pub supports_ui_remote_projects: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_MCP_APPS] (its threads' MCP app requests).
    pub supports_ui_mcp_apps: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP].
    pub supports_ui_remote_provider_setup: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_FLOWS].
    pub supports_ui_remote_provider_flows: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_STORAGE].
    pub supports_ui_remote_storage: bool,
    /// Peer advertises [crate::peer::MESH_CAP_MULTI_ACCOUNT_SETTINGS].
    pub supports_multi_account_settings: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_SKILLS_MCP].
    pub supports_ui_remote_skills_mcp: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_MCP_EDIT].
    pub supports_ui_remote_mcp_edit: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_CODEX_HOOKS].
    pub supports_ui_remote_codex_hooks: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_CODEX_IMPORT].
    pub supports_ui_remote_codex_import: bool,
    pub supports_ui_watch_policy: bool,
    /// Peer advertises [goat2_contracts::LIVE_ACCESS_CAPABILITY] (it enforces remote live access).
    pub supports_live_access: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_SOURCE_CONTROL].
    pub supports_ui_remote_source_control: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_COMPUTER_USE].
    pub supports_ui_remote_computer_use: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_DEVICES].
    pub supports_ui_remote_devices: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_PHONE_RELAY].
    pub supports_ui_remote_phone_relay: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_FLEET_ROUTING].
    pub supports_ui_remote_fleet_routing: bool,
    /// Peer advertises [crate::peer::MESH_CAP_CLOUD_AGENTS].
    pub supports_cloud_agents: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_MEMORY].
    pub supports_ui_remote_memory: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_BOTS].
    pub supports_ui_remote_bots: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_SECRETS].
    pub supports_ui_remote_secrets: bool,
    pub supports_ui_mark_read: bool,
    pub supports_ui_attachments: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_THREAD_COMMANDS].
    pub supports_ui_thread_commands: bool,
    /// Peer advertises [goat2_contracts::BOT_MODEL_POLICY_CAPABILITY] (S5c-C1b).
    pub supports_bot_model_policy: bool,
    /// Peer advertises [goat2_contracts::QUOTED_REPLY_CAPABILITY].
    pub supports_quoted_reply: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_THREAD_INTERACTION].
    pub supports_ui_thread_interaction: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_DELETE_ARCHIVE].
    pub supports_ui_delete_archive: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_SECRET_ANSWERS].
    pub supports_ui_secret_answers: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_SECRET_ENVELOPES].
    pub supports_ui_secret_envelopes: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_SECRET_ENVELOPES_V2].
    pub supports_ui_secret_envelopes_v2: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_PROVIDER_SECRET_ENVELOPE].
    pub supports_ui_provider_secret_envelope: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_ASSETS].
    pub supports_ui_assets: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_ARTIFACTS] (GOAT Artifacts P1-C).
    pub supports_ui_artifacts: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_REMOTE_SKILLS].
    pub supports_ui_remote_skills: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_SIDE_CHAT_FORK].
    pub supports_ui_side_chat_fork: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_MORE_THREAD_COMMANDS].
    pub supports_ui_more_thread_commands: bool,
    pub supports_ui_thread_workspace: bool,
    pub supports_ui_remove_worktree: bool,
    pub supports_ui_merge_receipts: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_WORKTREE_SCRIPTS].
    pub supports_ui_worktree_scripts: bool,
    /// Peer advertises [crate::peer::MESH_CAP_UI_BRANCH].
    pub supports_ui_branch: bool,
    /// Peer advertises [crate::peer::MESH_CAP_OPENCODEX_CHILD_SYNC].
    pub supports_opencodex_child_sync: bool,
    /// Peer advertises [crate::peer::MESH_CAP_FLEET_UPDATE_REPORT].
    pub supports_fleet_update_report: bool,
    pub supports_fleet_update_hub: bool,
    /// Peer advertises [crate::peer::MESH_CAP_FLEET_UPDATE_APPLY].
    pub supports_fleet_update_apply: bool,
    /// Peer advertises [crate::peer::MESH_CAP_FLEET_UPDATE_IDLE_GATE].
    pub supports_fleet_update_idle_gate: bool,
    /// Peer advertises [crate::peer::MESH_CAP_MACHINE_DRAIN] (#4438).
    pub supports_machine_drain: bool,
    /// Peer advertises [crate::peer::MESH_CAP_MACHINE_DECOMMISSION] (#4437).
    pub supports_machine_decommission: bool,
    /// Peer advertises [crate::peer::MESH_CAP_MACHINE_FORGET] (#4437).
    pub supports_machine_forget: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_WAIT_REPLY].
    pub supports_wait_reply: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_WAIT_RUN].
    pub supports_wait_run: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_ATTACHMENTS].
    pub supports_agent_attachments: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_REPORT_ATTACHMENTS].
    pub supports_report_attachments: bool,
    /// Peer advertises [crate::peer::MESH_CAP_REMOTE_ARTIFACTS].
    pub supports_artifacts: bool,
    pub deadline: tokio::time::Instant,
}

/// What an agent-origin write ([PeerRpcBody::is_agent_write]) on a [PeerRpcClient] carries of the
/// Pool's brain. Every dispatch path decides it right after the caller's write fence; an agent
/// write on a stream nobody stamped is refused before it is sent, so a new dispatch path cannot
/// skip the fence by accident.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BrainStamp {
    /// Not decided: an agent write is refused unsent.
    #[default]
    Unstamped,
    /// Not the Pool's main bot (the Pool off, another thread, outside a Pool), or a host-origin
    /// report: sent without a fence, as before.
    NotGated,
    /// The Pool's main bot under this machine's confirmed brain fence (needs a peer that checks
    /// it again).
    Fenced(PeerBrainFence),
}

impl PeerRpcClient {
    /// The peer advertised `capability` in its hello.
    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }

    /// Stamps this stream's agent writes. A fenced stamp needs a peer that checks the fence again:
    /// an older peer is refused here, before anything is sent.
    pub async fn stamp(&mut self, stamp: BrainStamp) -> Result<(), SurfaceResult> {
        if matches!(stamp, BrainStamp::Fenced(_)) && !self.supports_brain_fence {
            let _ = tokio::time::timeout(Duration::from_millis(500), self.socket.close(None)).await;
            return Err(SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "brain_fence_unsupported",
                format!(
                    "{} does not advertise {}: the Pool's main bot dispatches only to machines that check its brain fence again, so nothing was sent; update GOAT 2 there",
                    self.peer_name,
                    crate::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE
                ),
                false,
            ));
        }
        self.brain = stamp;
        Ok(())
    }
}
