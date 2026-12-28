//! The port between the local-UI MCP OAuth routes (goat2-host-ws) and the broker that runs the
//! flows (goat2-host-mcp, W4-5). Both sit on layer 5 and cannot name each other; the facade wires
//! the broker in as an `Arc<dyn McpOAuthApi>`.

use async_trait::async_trait;
use goat2_contracts::{
    McpOAuthErrorCode, McpOAuthLoginRequest, McpOAuthLoginResponse, McpOAuthStatusResponse,
};

/// Query parameters of the loopback callback. `Debug` hides the state and the code.
#[derive(Default, Clone, serde::Deserialize)]
pub struct McpOAuthCallback {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub iss: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl std::fmt::Debug for McpOAuthCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthCallback")
            .field("state", &self.state.as_ref().map(|_| "<redacted>"))
            .field("code", &self.code.as_ref().map(|_| "<redacted>"))
            .field("iss", &self.iss)
            .field("error", &self.error)
            .finish()
    }
}

/// What the MCP OAuth routes need from the broker.
#[async_trait]
pub trait McpOAuthApi: Send + Sync + 'static {
    /// Every configured HTTP MCP server's sign-in state.
    fn status(&self) -> McpOAuthStatusResponse;
    /// Starts a sign-in; `redirect_uri` is this host's loopback callback.
    async fn begin_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode>;
    /// Why nobody may sign in to this Google Workspace server now: the AI-transfer policy, which
    /// begin_login applies too. None for every other server.
    fn connect_refusal(
        &self,
        _server: &str,
    ) -> Option<crate::core::google_ai_transfer::TransferRefusal> {
        None
    }
    /// Finishes a sign-in from the callback; returns the server name.
    async fn complete_login(&self, callback: McpOAuthCallback)
    -> Result<String, McpOAuthErrorCode>;
    /// Looks up any registered mobile return scheme (`goat2`, `goat2-dev`, `goat2-preview`)
    /// associated with a callback `state` token BEFORE or AFTER completion (metadata-only).
    fn take_mobile_return_scheme(&self, _state: &str) -> Option<String> {
        None
    }
    /// Dispatches a human-approved Draft-to-Send envelope once to the upstream MCP server after
    /// re-checking live connector state, bot policy, account token binding, mutable draft hash,
    /// and upstream JSON-RPC success (never resending on 401).
    async fn execute_approved_draft_send(
        &self,
        _dispatch: &crate::connectors::PendingDraftSendDispatch,
    ) -> Result<serde_json::Value, String> {
        Err("Draft-to-Send dispatch is not supported by this OAuth broker.".to_owned())
    }
    /// Whether a Google Workspace connector's renewal was refused: the person signs in again, or
    /// disconnects and deletes the data. Nothing is deleted without that choice.
    fn needs_reauth_or_disconnect(&self, _server: &str) -> bool {
        false
    }
    /// Signs out of a server (all accounts).
    async fn revoke(&self, server: &str) -> Result<(), McpOAuthErrorCode>;
    /// Signs out of a single named account (`Some(id)`) or all accounts (`None`) for `server`.
    async fn revoke_account(
        &self,
        server: &str,
        account_id: Option<&str>,
    ) -> Result<(), McpOAuthErrorCode> {
        let _ = account_id;
        self.revoke(server).await
    }
    /// Seals a write-only connector vault secret (BYO OAuth client ID/secret, API key) under the
    /// authoritative OS keychain / master key.
    fn save_sealed_connector_secret(
        &self,
        _slot_key: &str,
        _plaintext: &[u8],
    ) -> Result<(), McpOAuthErrorCode> {
        Err(McpOAuthErrorCode::Store)
    }
    /// Whether a connector vault slot holds a secret. Never returns the value.
    fn has_sealed_connector_secret(&self, _slot_key: &str) -> bool {
        false
    }
    /// Deletes every saved secret of a removed declarative connector.
    fn remove_connector_install_secrets(&self, _server: &str) -> Result<(), McpOAuthErrorCode> {
        Err(McpOAuthErrorCode::Store)
    }
    /// Keeps other changes through a declarative connector waiting while the guard lives, so an approved draft is
    /// checked and sent without an edit in between. `None` when there is nothing to hold.
    async fn hold_connector_changes(
        &self,
        _server: &str,
        _payload: &serde_json::Value,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        None
    }
    /// Checks a connector after an install or a saved secret and records its tools, which connects it once a person
    /// agreed to them. The error says what is still missing.
    async fn verify_connector(&self, _server: &str) -> Result<(), String> {
        Err("Connectors cannot be checked on this host.".to_owned())
    }
    /// Verifies and hydrates the exact `(server, account_id)` tool surface from upstream
    /// `tools/list` (handling Streamable HTTP `initialize`/sessions, SSE event-streams, and
    /// pagination), recording both tool descriptors and billable markers atomically.
    async fn verify_peer_tool_surface(
        &self,
        _server: &str,
        _account_id: Option<&str>,
        _allow_legacy_fallback: bool,
    ) -> Result<(), String> {
        Err("Peer tool surface verification is not supported by this OAuth broker.".to_owned())
    }
    /// Resolves a live upstream draft via the executing peer's OAuth broker + NetGuard. `mailbox` is the shared Outlook
    /// mailbox the draft is in.
    async fn resolve_peer_draft(
        &self,
        _server: &str,
        _account_id: Option<&str>,
        _allow_legacy_fallback: bool,
        _upstream_url: &str,
        _draft_id: &str,
        _mailbox: Option<&str>,
    ) -> Option<serde_json::Value> {
        None
    }
    /// Forwards a Pen 2 remote MCP proxy call through the executing peer's OAuth broker + NetGuard
    /// with UTF-8-safe streaming 3-form redaction and a 16 MiB response cap.
    async fn forward_peer_mcp_call(
        &self,
        _server: &str,
        _account_id: Option<&str>,
        _allow_legacy_fallback: bool,
        _is_non_oauth_managed: bool,
        _upstream_url: &str,
        _payload: &serde_json::Value,
    ) -> Result<(u16, Vec<u8>), String> {
        Err("Peer MCP execution forwarding is not supported by this OAuth broker.".to_owned())
    }
    /// Bumped whenever a server's sign-in state changes (a sign-in started, its callback ended it,
    /// or a sign-out); the UI sockets of this machine hear `sign_in_changed`. None = no feed.
    fn watch_changes(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
}
