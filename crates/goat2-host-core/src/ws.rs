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
    pub(crate) fn ws_remote(&self) -> Result<&Arc<dyn WsRemoteSurface>, CommandError> {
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
    use goat2_contracts::{ClientFrame, CommandError, ThreadId};
    use serde_json::Value;

    use crate::core::Host;

    pub(crate) use goat2_host_peer::remote_panel::panel_thread_id;
    pub(crate) use goat2_host_ports::ws::remote_panel::validate::{
        WorkspaceAccess, validate_peer_git_repo_boundary, validate_peer_thread_cwd,
    };
    pub(crate) use goat2_host_ports::ws::remote_panel::{
        clear_panel_machine, is_forge_write_panel_frame, is_mutating_panel_frame,
        requires_pr_templates,
    };

    pub(crate) async fn execute_peer_panel_frame(
        host: &Host,
        frame: Box<ClientFrame>,
        allow: Option<crate::terminal::client::FrameGuard>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        host.ws_remote()?
            .execute_peer_panel_frame(host, frame, allow, peer_node_id)
            .await
    }

    pub(crate) async fn mint_peer_workspace_asset(
        host: &Host,
        thread_id: &ThreadId,
        cwd: &str,
        relative_path: String,
    ) -> Result<goat2_contracts::mcp_app::AssetUrl, CommandError> {
        host.ws_remote()?
            .mint_peer_workspace_asset(host, thread_id, cwd, relative_path)
            .await
    }
}

pub mod remote_projects {
    use goat2_contracts::{ClientFrame, CommandError};
    use serde_json::Value;

    use crate::core::Host;

    pub(crate) use goat2_host_peer::remote_projects::{
        clear_projects_machine, is_mutating_projects_frame,
    };

    pub(crate) async fn execute_peer_projects_frame(
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        host.ws_remote()?
            .execute_peer_projects_frame(host, frame, peer_node_id)
            .await
    }
}

pub mod remote_settings {
    use goat2_contracts::{
        ClientFrame, CommandError, ProviderAccountEdit, ProviderCodeMode, ProviderInstanceId,
    };
    use serde_json::Value;

    use crate::core::Host;

    pub(crate) use goat2_host_peer::remote_settings::{
        clear_settings_machine, is_mutating_settings_frame,
    };

    pub(crate) async fn execute_peer_settings_frame(
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        host.ws_remote()?
            .execute_peer_settings_frame(host, frame, peer_node_id)
            .await
    }

    pub(crate) async fn execute_peer_provider_flow_frame(
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        host.ws_remote()?
            .execute_peer_provider_flow_frame(host, frame, peer_node_id)
            .await
    }

    pub(crate) async fn execute_peer_patch_provider_instance(
        host: &Host,
        client_request_id: String,
        instance_id: ProviderInstanceId,
        enabled: Option<bool>,
        code_mode: Option<ProviderCodeMode>,
    ) -> Result<Value, CommandError> {
        host.ws_remote()?
            .execute_peer_patch_provider_instance(
                host,
                client_request_id,
                instance_id,
                enabled,
                code_mode,
            )
            .await
    }

    pub(crate) async fn execute_peer_patch_provider_accounts(
        host: &Host,
        client_request_id: String,
        driver: String,
        edit: ProviderAccountEdit,
    ) -> Result<Value, CommandError> {
        host.ws_remote()?
            .execute_peer_patch_provider_accounts(host, client_request_id, driver, edit)
            .await
    }
}
