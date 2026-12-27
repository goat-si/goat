//! The host half of goat2-host's `ws` module: pure peer-frame helpers live in `goat2-host-peer`
//! and `goat2-host-ports`, while the peer frame executors (`remote_panel`, `remote_projects`,
//! `remote_settings`, `remote_storage`) live above host-core in `goat2-host-ws` (P16-1 C1.3) and
//! are installed through [crate::core::HostOptions::ws_remote].

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, CommandError, ProviderAccountEdit, ProviderCodeMode, ProviderInstanceId, ThreadId,
};
use serde_json::Value;

pub use goat2_host_ports::ws::*;

use crate::api::{Reason, command_error};
use crate::core::{Host, HostOptions};

const NO_WS_REMOTE: &str =
    "This host was opened without its remote WebSocket frame surface (goat2-host installs it).";

/// Peer frame executors implemented by `goat2-host-ws` (L6) and installed by `goat2-host`.
#[async_trait]
pub trait WsRemoteSurface: Send + Sync + 'static {
    async fn execute_peer_panel_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        allow: Option<crate::terminal::client::FrameGuard>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError>;

    async fn mint_peer_workspace_asset(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        cwd: &str,
        relative_path: String,
    ) -> Result<goat2_contracts::mcp_app::AssetUrl, CommandError>;

    async fn execute_peer_projects_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError>;

    async fn execute_peer_settings_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError>;

    async fn execute_peer_provider_flow_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError>;

    async fn execute_peer_patch_provider_instance(
        &self,
        host: &Host,
        client_request_id: String,
        instance_id: ProviderInstanceId,
        enabled: Option<bool>,
        code_mode: Option<ProviderCodeMode>,
    ) -> Result<Value, CommandError>;

    async fn execute_peer_patch_provider_accounts(
        &self,
        host: &Host,
        client_request_id: String,
        driver: String,
        edit: ProviderAccountEdit,
    ) -> Result<Value, CommandError>;
}

impl Host {
    #[allow(clippy::result_large_err)] // reason: returns CommandError directly to peer frame callers
    /// The installed peer frame executors, or the refusal of a host opened without them.
    pub fn ws_remote(&self) -> Result<&Arc<dyn WsRemoteSurface>, CommandError> {
        self.inner
            .opts
            .ws_remote
            .as_ref()
            .ok_or_else(|| command_error(Reason::NotAvailable, NO_WS_REMOTE))
    }
}

impl HostOptions {
    /// Installs the peer WebSocket frame executors (`goat2-host-ws`).
    pub fn with_ws_remote(mut self, surface: Arc<dyn WsRemoteSurface>) -> Self {
        self.ws_remote = Some(surface);
        self
    }
}

pub mod remote_panel {
    pub(crate) use goat2_host_ports::ws::remote_panel::validate::{
        WorkspaceAccess, validate_peer_git_repo_boundary, validate_peer_thread_cwd,
    };
}

pub mod remote_projects {
    pub(crate) use goat2_host_peer::remote_projects::{
        clear_projects_machine, is_mutating_projects_frame,
    };
}
