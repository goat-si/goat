//! Host-side peer WebSocket frame executors moved up out of `goat2-host-core` (P16-1 C1.3).

use async_trait::async_trait;
use goat2_contracts::{
    ClientFrame, CommandError, ProviderAccountEdit, ProviderCodeMode, ProviderInstanceId, ThreadId,
};
use goat2_host_core::core::Host;
use goat2_host_core::ws::WsRemoteSurface;
use serde_json::Value;

pub mod remote_panel;
pub mod remote_projects;
pub mod remote_settings;
pub mod remote_storage;

/// Installs the peer WebSocket frame executors on [HostOptions::with_ws_remote].
pub struct WsRemoteDispatch;

#[async_trait]
impl WsRemoteSurface for WsRemoteDispatch {
    async fn execute_peer_panel_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        allow: Option<goat2_host_core::terminal::client::FrameGuard>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        remote_panel::execute_peer_panel_frame(host, frame, allow, peer_node_id).await
    }

    async fn mint_peer_workspace_asset(
        &self,
        host: &Host,
        thread_id: &ThreadId,
        cwd: &str,
        relative_path: String,
    ) -> Result<goat2_contracts::mcp_app::AssetUrl, CommandError> {
        remote_panel::mint_peer_workspace_asset(host, thread_id, cwd, relative_path).await
    }

    async fn execute_peer_projects_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        remote_projects::execute_peer_projects_frame(host, frame, peer_node_id).await
    }

    async fn execute_peer_settings_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        remote_settings::execute_peer_settings_frame(host, frame, peer_node_id).await
    }

    async fn execute_peer_provider_flow_frame(
        &self,
        host: &Host,
        frame: Box<ClientFrame>,
        peer_node_id: &str,
    ) -> Result<Value, CommandError> {
        remote_settings::execute_peer_provider_flow_frame(host, frame, peer_node_id).await
    }

    async fn execute_peer_patch_provider_instance(
        &self,
        host: &Host,
        client_request_id: String,
        instance_id: ProviderInstanceId,
        enabled: Option<bool>,
        code_mode: Option<ProviderCodeMode>,
    ) -> Result<Value, CommandError> {
        remote_settings::execute_peer_patch_provider_instance(
            host,
            client_request_id,
            instance_id,
            enabled,
            code_mode,
        )
        .await
    }

    async fn execute_peer_patch_provider_accounts(
        &self,
        host: &Host,
        client_request_id: String,
        driver: String,
        edit: ProviderAccountEdit,
    ) -> Result<Value, CommandError> {
        remote_settings::execute_peer_patch_provider_accounts(host, client_request_id, driver, edit)
            .await
    }
}
