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
        McpOAuthBroker::begin_login(self, req, redirect_uri).await
    }

    async fn complete_login(
        &self,
        callback: McpOAuthCallback,
    ) -> Result<String, McpOAuthErrorCode> {
        McpOAuthBroker::complete_login(self, callback).await
    }

    fn take_mobile_return_scheme(&self, state: &str) -> Option<String> {
        McpOAuthBroker::take_mobile_return_scheme(self, state)
    }

    async fn execute_approved_draft_send(
        &self,
        server: &str,
        account_id: Option<&str>,
        body_bytes: Vec<u8>,
    ) -> Result<serde_json::Value, String> {
        McpOAuthBroker::execute_approved_draft_send(self, server, account_id, body_bytes).await
    }

    async fn revoke(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        McpOAuthBroker::revoke(self, server).await
    }

    fn watch_changes(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(McpOAuthBroker::watch_changes(self))
    }
}
