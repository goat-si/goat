//! [McpOAuthApi] for the broker, so goat2-host-ws can serve the UI routes without naming this
//! crate.

use async_trait::async_trait;
use goat2_contracts::{
    McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthLoginResponse, McpOAuthStatusResponse,
};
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
        McpOAuthBroker::begin_login(self, req, redirect_uri).await
    }

    async fn complete_login(
        &self,
        callback: McpOAuthCallback,
    ) -> Result<String, McpOAuthErrorCode> {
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
        let noted = self
            .note_unpurged(server)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        let result = McpOAuthBroker::revoke(self, server).await;
        self.still_signed_in(noted, &result);
        result
    }

    async fn revoke_account(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Result<(), McpOAuthErrorCode> {
        let noted = self
            .note_unpurged(server)
            .map_err(|_| McpOAuthErrorCode::Store)?;
        let result = McpOAuthBroker::revoke_account(self, server, account_id).await;
        self.still_signed_in(noted, &result);
        result
    }

    fn save_sealed_connector_secret(
        &self,
        slot_key: &str,
        plaintext: &[u8],
    ) -> Result<(), McpOAuthErrorCode> {
        McpOAuthBroker::save_sealed_connector_secret(self, slot_key, plaintext)
    }

    async fn resolve_peer_draft(
        &self,
        server: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        upstream_url: &str,
        draft_id: &str,
    ) -> Option<serde_json::Value> {
        McpOAuthBroker::resolve_peer_draft(
            self,
            server,
            account_id,
            allow_legacy_fallback,
            upstream_url,
            draft_id,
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

impl McpOAuthBroker {
    /// A sign-out that failed left the connector as it was, so its note goes.
    fn still_signed_in(&self, noted: Option<&str>, result: &Result<(), McpOAuthErrorCode>) {
        if let (Some(id), Err(code)) = (noted, result)
            && *code != McpOAuthErrorCode::NotHttpServer
            && let Some(svc) = self.connectors_service()
            && let Err(error) = svc.google_purges.clear_unpurged(id)
        {
            tracing::warn!(%error, "a failed sign-out is still noted as signed out");
        }
    }
}
