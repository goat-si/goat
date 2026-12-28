//! [McpOAuthApi] for the broker, so goat2-host-ws can serve the UI routes without naming this
//! crate.

use async_trait::async_trait;
use goat2_contracts::{
    McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthLoginResponse, McpOAuthStatusResponse,
};
use goat2_host_ports::core::google_ai_transfer::TransferRefusal;
use goat2_host_ports::mcp_oauth::{McpOAuthApi, McpOAuthCallback};

use super::McpOAuthBroker;

#[async_trait]
impl McpOAuthApi for McpOAuthBroker {
    fn status(&self) -> McpOAuthStatusResponse {
        McpOAuthBroker::status(self)
    }

    async fn begin_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        if self.disconnect_unfinished(&req.server) {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        // The route asks connect_refusal for the words.
        if self.workspace_connect_refusal(&req.server).is_some() {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        McpOAuthBroker::begin_login(self, req, redirect_uri).await
    }

    fn connect_refusal(&self, server: &str) -> Option<TransferRefusal> {
        self.workspace_connect_refusal(server)
    }

    async fn complete_login(
        &self,
        callback: McpOAuthCallback,
    ) -> Result<String, McpOAuthErrorCode> {
        // Consent can end while the browser is open. Asked before any token is fetched, so another
        // account of the app stays signed in.
        let refused = |server: &str| self.workspace_connect_refusal(server).is_some();
        if self.drop_pending_if(callback.state.as_deref(), refused) {
            return Err(McpOAuthErrorCode::InvalidState);
        }
        let server = McpOAuthBroker::complete_login(self, callback).await?;
        // A sign-in that began before the disconnect was confirmed can end after its sign-out.
        if self.disconnect_unfinished(&server) {
            McpOAuthBroker::revoke(self, &server).await?;
            return Err(McpOAuthErrorCode::InvalidState);
        }
        Ok(server)
    }

    fn take_mobile_return_scheme(&self, state: &str) -> Option<String> {
        McpOAuthBroker::take_mobile_return_scheme(self, state)
    }

    async fn execute_approved_draft_send(
        &self,
        dispatch: &goat2_host_ports::connectors::PendingDraftSendDispatch,
    ) -> Result<serde_json::Value, String> {
        McpOAuthBroker::execute_approved_draft_send(self, dispatch).await
    }

    fn needs_reauth_or_disconnect(&self, server: &str) -> bool {
        McpOAuthBroker::needs_reauth_or_disconnect(self, server)
    }

    async fn revoke(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        // The confirmed disconnect calls the broker itself. This is every other sign-out.
        self.note_unpurged(server)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        self.forget_transfer_consent(server)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        McpOAuthBroker::revoke(self, server).await
    }

    async fn revoke_account(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Result<(), McpOAuthErrorCode> {
        self.note_unpurged(server)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        if account_id.is_none() {
            return McpOAuthApi::revoke(self, server).await;
        }
        McpOAuthBroker::revoke_account(self, server, account_id).await?;
        // Another account of the app stays connected, and the agreement with it.
        if self.has_sign_in(server)? {
            return Ok(());
        }
        self.forget_transfer_consent(server)
            .map_err(|_| McpOAuthErrorCode::Store)
    }

    fn save_sealed_connector_secret(
        &self,
        slot_key: &str,
        plaintext: &[u8],
    ) -> Result<(), McpOAuthErrorCode> {
        McpOAuthBroker::save_sealed_connector_secret(self, slot_key, plaintext)
    }

    fn has_sealed_connector_secret(&self, slot_key: &str) -> bool {
        McpOAuthBroker::has_sealed_connector_secret(self, slot_key)
    }

    fn remove_connector_install_secrets(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        McpOAuthBroker::remove_connector_install_secrets(self, server)
    }

    async fn hold_connector_changes(
        &self,
        server: &str,
        payload: &serde_json::Value,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        McpOAuthBroker::hold_connector_changes(self, server, payload).await
    }

    async fn verify_connector(&self, server: &str) -> Result<(), String> {
        self.clear_discovery_cooldown(server);
        self.verify_and_sync_connector_surface(server, None, true, None)
            .await
            .map(|_| ())
    }

    async fn verify_peer_tool_surface(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
    ) -> Result<(), String> {
        self.verify_and_sync_connector_surface(server, account_id, allow_legacy_fallback, None)
            .await
            .map(|_| ())
    }

    async fn resolve_peer_draft(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: &str,
        draft_id: &str,
        mailbox: Option<&str>,
    ) -> Option<serde_json::Value> {
        McpOAuthBroker::resolve_peer_draft(
            self,
            server,
            account_id,
            allow_legacy_fallback,
            upstream_url,
            draft_id,
            mailbox,
        )
        .await
    }

    async fn forward_peer_mcp_call(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        is_non_oauth_managed: bool,
        upstream_url: &str,
        payload: &serde_json::Value,
    ) -> Result<(u16, Vec<u8>), String> {
        McpOAuthBroker::forward_peer_mcp_call(
            self,
            server,
            account_id,
            allow_legacy_fallback,
            is_non_oauth_managed,
            upstream_url,
            payload,
        )
        .await
    }

    fn watch_changes(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(McpOAuthBroker::watch_changes(self))
    }
}
