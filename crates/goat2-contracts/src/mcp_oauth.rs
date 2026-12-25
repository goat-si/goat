//! Centralized MCP OAuth 2.1 gateway contracts (W4-5).
//!
//! A person signs in once per external HTTP MCP server; the host keeps the tokens (encrypted in
//! goat2-host-secrets) and every engine reaches the server through the host gateway at
//! [MCP_OAUTH_GATEWAY_PREFIX]`<server>`. These are the local-UI HTTP API shapes
//! (`/api/mcp/oauth/*`). None of them carries a token, a client secret, a PKCE verifier or an
//! authorization code: the wire only ever sees metadata.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Loopback redirect target registered with the authorization server (RFC 8252 section 7.3).
pub const MCP_OAUTH_CALLBACK_PATH: &str = "/api/mcp/oauth/callback";
/// `GET`: every HTTP MCP server's sign-in state ([McpOAuthStatusResponse]).
pub const MCP_OAUTH_STATUS_PATH: &str = "/api/mcp/oauth/status";
/// `POST` [McpOAuthLoginRequest] -> [McpOAuthLoginResponse].
pub const MCP_OAUTH_LOGIN_PATH: &str = "/api/mcp/oauth/login";
/// `POST` [McpOAuthRevokeRequest]: sign out (revoke at the server when it offers RFC 7009, then
/// delete the local record).
pub const MCP_OAUTH_REVOKE_PATH: &str = "/api/mcp/oauth/revoke";
/// Engines reach an OAuth-connected server at `<host origin>/mcp/gateway/<server name>`.
pub const MCP_OAUTH_GATEWAY_PREFIX: &str = "/mcp/gateway/";
/// Home host, ui token, `?machine=<nodeId>`: another machine's HTTP MCP servers, with the same
/// bodies and answers as [MCP_OAUTH_STATUS_PATH], [MCP_OAUTH_LOGIN_PATH] and
/// [MCP_OAUTH_REVOKE_PATH]. The home host relays them over Pen 2; a sign-in returns to
/// [MCP_OAUTH_CALLBACK_PATH] on a loopback listener the home host opens for that sign-in alone
/// (`127.0.0.1`, its own port), which hands the answer to that machine once. That machine
/// exchanges the code and keeps the tokens: no token crosses Pen 2. Too many relayed sign-ins
/// waiting at once are refused with [McpOAuthErrorCode::TooManySignIns].
pub const MCP_OAUTH_REMOTE_STATUS_PATH: &str = "/api/mcp/oauth/remote/status";
/// See [MCP_OAUTH_REMOTE_STATUS_PATH].
pub const MCP_OAUTH_REMOTE_LOGIN_PATH: &str = "/api/mcp/oauth/remote/login";
/// See [MCP_OAUTH_REMOTE_STATUS_PATH].
pub const MCP_OAUTH_REMOTE_REVOKE_PATH: &str = "/api/mcp/oauth/remote/revoke";
/// Peer routes (Pen 2, `ManageSettings`) the home host calls on the machine that owns the servers.
/// `GET`: [McpOAuthStatusResponse].
pub const MCP_OAUTH_PEER_STATUS_PATH: &str = "/peer/mcp/oauth/status";
/// `POST` [McpOAuthPeerLoginRequest] -> [McpOAuthLoginResponse].
pub const MCP_OAUTH_PEER_LOGIN_PATH: &str = "/peer/mcp/oauth/login";
/// `POST` [McpOAuthRevokeRequest] -> [McpOAuthStatusResponse].
pub const MCP_OAUTH_PEER_REVOKE_PATH: &str = "/peer/mcp/oauth/revoke";
/// `POST` [McpOAuthPeerCompleteRequest] -> [McpOAuthPeerCompleteResponse].
pub const MCP_OAUTH_PEER_COMPLETE_PATH: &str = "/peer/mcp/oauth/complete";
/// Most scopes a login request may name.
pub const MAX_MCP_OAUTH_SCOPES: usize = 32;
/// Longest scope token or static client id accepted from the UI.
pub const MAX_MCP_OAUTH_FIELD_CHARS: usize = 256;

/// Whether `url` is a host MCP gateway address (`http://<loopback>:<port>/mcp/gateway/<name>`).
/// Engines without HTTP MCP use it to route such an entry through their stdio bridge.
pub fn is_goat_mcp_gateway_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let Some(slash) = rest.find('/') else {
        return false;
    };
    let (authority, path) = rest.split_at(slash);
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => return false,
    };
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
        && path
            .strip_prefix(MCP_OAUTH_GATEWAY_PREFIX)
            .is_some_and(crate::is_valid_mcp_server_name)
}

/// A relayed sign-in must return to [MCP_OAUTH_CALLBACK_PATH] over HTTP on an explicit
/// port of `127.0.0.1` or `[::1]` (RFC 8252 section 7.3).
pub fn is_loopback_callback_uri(uri: &str) -> bool {
    // Match the raw spelling before URL normalization can erase userinfo or an explicit :80.
    let Some(port) = uri
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| uri.strip_prefix("http://[::1]:"))
        .and_then(|rest| rest.strip_suffix(MCP_OAUTH_CALLBACK_PATH))
    else {
        return false;
    };
    port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p != 0)
}

/// RFC 6749 section 3.3 scope token characters: %x21 / %x23-5B / %x5D-7E (no space, quote or
/// backslash).
fn is_scope_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_MCP_OAUTH_FIELD_CHARS
        && s.bytes()
            .all(|b| b == 0x21 || (0x23..=0x5b).contains(&b) || (0x5d..=0x7e).contains(&b))
}

/// Sign-in state of one HTTP MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpOAuthState {
    /// No OAuth session: engines get the server with its configured headers only.
    SignedOut,
    /// A browser sign-in was started and its callback has not arrived yet.
    Pending,
    /// Tokens are stored; engines reach the server through the gateway.
    Connected,
    /// The server refused the stored tokens and refresh failed: sign in again.
    NeedsSignIn,
}

/// Which sign-in this machine runs changed (`sign_in_changed`): a browser sign-in for an HTTP MCP
/// server, the GitHub App device sign-in or the local GOAT account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SignInChangeKind {
    /// An MCP server sign-in started, finished, failed or was signed out: read
    /// `GET /api/mcp/oauth/status` again.
    McpOAuth,
    /// A GitHub App sign-in started, finished, failed, was cancelled or signed out: read
    /// `forge_github_app` action `status` again.
    GithubApp,
    /// The local account changed. Re-read GET /api/account/status.
    Account,
    /// Discard outstanding sign-ins before re-reading account status after sign-out or unbind.
    AccountSignedOut,
}

/// How GOAT obtained its OAuth client id for a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpOAuthClientKind {
    /// RFC 7591 Dynamic Client Registration.
    Dynamic,
    /// A client id the person entered.
    Static,
    /// SEP-991 Client ID Metadata Document (only when host CIMD metadata URL is configured).
    Cimd,
}

/// Fixed, secret-free reason a sign-in or refresh failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpOAuthErrorCode {
    /// The server is not a configured HTTP MCP server.
    NotHttpServer,
    /// The server did not advertise OAuth (no RFC 9728 / RFC 8414 metadata).
    OauthUnsupported,
    /// Metadata could not be fetched or did not validate (issuer or resource mismatch).
    Discovery,
    /// A metadata, registration or token URL pointed somewhere GOAT refuses to call (SSRF guard).
    UnsafeEndpoint,
    /// The authorization server does not offer PKCE S256.
    PkceUnsupported,
    /// No registration endpoint and no static client id.
    RegistrationUnavailable,
    /// Dynamic Client Registration failed.
    Registration,
    /// Dynamic Client Registration was refused with HTTP 401/403; enter a pre-registered client ID.
    DcrForbidden,
    /// The authorization code exchange failed.
    TokenExchange,
    /// Refreshing the access token failed.
    Refresh,
    /// The callback state is unknown, used or expired.
    InvalidState,
    /// The callback `iss` did not match the authorization server (RFC 9207).
    IssuerMismatch,
    /// The person or the server declined the authorization.
    AccessDenied,
    /// The encrypted token store could not be read or written.
    Store,
    /// The encrypted token store is locked (keychain master key mismatch or sealed bundle tamper).
    StoreLocked,
    /// The request was malformed.
    InvalidRequest,
    /// Too many sign-ins for other machines are waiting for the browser on this machine (the
    /// home host's cap per machine or in all); finish or let one expire, then try again.
    TooManySignIns,
}

impl McpOAuthErrorCode {
    /// Fixed human-readable message (never includes server output or secrets).
    pub fn message(self) -> &'static str {
        match self {
            Self::NotHttpServer => "This MCP server is not an HTTP server configured on this host.",
            Self::OauthUnsupported => "This MCP server does not advertise OAuth sign-in.",
            Self::Discovery => "The server's OAuth metadata could not be read or did not validate.",
            Self::UnsafeEndpoint => {
                "The server's OAuth metadata points to an address GOAT will not call."
            }
            Self::PkceUnsupported => "The authorization server does not support PKCE (S256).",
            Self::RegistrationUnavailable => {
                "The authorization server has no client registration; enter a client ID."
            }
            Self::Registration => "Client registration with the authorization server failed.",
            Self::DcrForbidden => {
                "The authorization server refused dynamic client registration (401/403); enter a client ID."
            }
            Self::TokenExchange => "The authorization server did not issue tokens.",
            Self::Refresh => "The session expired and could not be renewed; sign in again.",
            Self::InvalidState => "This sign-in link is unknown, used or expired.",
            Self::IssuerMismatch => "The sign-in answer came from an unexpected server.",
            Self::AccessDenied => "Sign-in was declined.",
            Self::Store => "The token store could not be read or written.",
            Self::StoreLocked => {
                "The encrypted token store is locked; unlock or restore the sealing key before modifying sign-ins."
            }
            Self::InvalidRequest => "The sign-in request was malformed.",
            Self::TooManySignIns => {
                "Too many sign-ins are waiting for the browser. Finish one or wait a few minutes, then try again."
            }
        }
    }
}

/// One HTTP MCP server's OAuth connection, metadata only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthConnection {
    pub server: String,
    /// Optional multi-account identifier (`None` = default account for backward compatibility).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    /// Optional human-readable label for this account slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_label: Option<String>,
    pub state: McpOAuthState,
    /// Authorization server issuer, once discovered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub issuer: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client: Option<McpOAuthClientKind>,
    /// When the current access token expires (Unix ms), if the server said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expires_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated_at_ms: Option<i64>,
    /// Why the stored session stopped working, or how the last sign-in ended when it did not
    /// finish (`access_denied` when the person declined it). A new sign-in clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<McpOAuthErrorCode>,
}

/// `GET /api/mcp/oauth/status`: one entry per configured HTTP MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthStatusResponse {
    pub connections: Vec<McpOAuthConnection>,
    /// Google Workspace connectors whose data stayed after a sign-out
    /// ([crate::ConnectorsSnapshot::google_data_pending_purge]). This is also the answer to a sign-out.
    #[serde(default)]
    pub google_data_pending_purge: Vec<crate::GoogleDataPendingPurge>,
}

/// `POST /api/mcp/oauth/login`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpOAuthLoginRequest {
    pub server: String,
    /// Optional multi-account identifier (`None` = default account).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    /// Optional human-readable label for this account slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_label: Option<String>,
    /// A pre-registered public client id, used when the server has no Dynamic Client Registration
    /// (or instead of it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_id: Option<String>,
    /// Scopes to request; absent uses the server's advertised `scopes_supported` or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scopes: Option<Vec<String>>,
    /// When true, callback completion redirects back to the registered mobile app scheme with
    /// state + result only (never raw tokens or codes).
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(optional, as = "Option<bool>")]
    pub return_to_mobile_app: bool,
    /// Registered mobile build scheme (`goat2`, `goat2-dev`, `goat2-preview`, `goat2-native`, `goat2-native-dev`) when returning to mobile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mobile_scheme: Option<String>,
}

impl McpOAuthLoginRequest {
    /// Shape checks the host applies before any network call.
    pub fn validate(&self) -> Result<(), McpOAuthErrorCode> {
        let field_ok = |s: &str| {
            !s.is_empty()
                && s.chars().count() <= MAX_MCP_OAUTH_FIELD_CHARS
                && s.chars().all(|c| c.is_ascii_graphic())
        };
        if !crate::is_valid_mcp_server_name(&self.server) {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if let Some(account_id) = &self.account_id
            && !crate::connector::is_valid_connector_account_id(account_id)
        {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if let Some(label) = &self.account_label
            && (label.trim().is_empty()
                || label.chars().count() > MAX_MCP_OAUTH_FIELD_CHARS
                || label.chars().any(char::is_control))
        {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if let Some(scheme) = &self.mobile_scheme
            && !crate::connector::is_valid_mobile_oauth_scheme(scheme)
        {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if self.return_to_mobile_app
            && self
                .mobile_scheme
                .as_deref()
                .is_some_and(|s| !crate::connector::is_valid_mobile_oauth_scheme(s))
        {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if let Some(id) = &self.client_id
            && !field_ok(id)
        {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        if let Some(scopes) = &self.scopes
            && (scopes.len() > MAX_MCP_OAUTH_SCOPES || !scopes.iter().all(|s| is_scope_token(s)))
        {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        Ok(())
    }
}

/// Answer to [McpOAuthLoginRequest]: open `authorization_url` in the person's browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthLoginResponse {
    pub server: String,
    pub authorization_url: String,
    /// The sign-in must finish before this time (Unix ms).
    pub expires_at_ms: i64,
}

/// `POST /api/mcp/oauth/revoke`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpOAuthRevokeRequest {
    pub server: String,
    /// Optional multi-account identifier (`Some(id)` revokes that account; `None` revokes all accounts for the server).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
}

/// [MCP_OAUTH_PEER_LOGIN_PATH]: a sign-in another machine starts for this one; the answer returns
/// to `redirect_uri`, that machine's loopback callback ([is_loopback_callback_uri]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpOAuthPeerLoginRequest {
    pub login: McpOAuthLoginRequest,
    pub redirect_uri: String,
}

impl McpOAuthPeerLoginRequest {
    /// [McpOAuthLoginRequest::validate] and a loopback callback redirect.
    pub fn validate(&self) -> Result<(), McpOAuthErrorCode> {
        self.login.validate()?;
        if !is_loopback_callback_uri(&self.redirect_uri) {
            return Err(McpOAuthErrorCode::InvalidRequest);
        }
        Ok(())
    }
}

/// [MCP_OAUTH_PEER_COMPLETE_PATH]: the authorization server's answer, as the home host's callback
/// received it. The code is useless without the PKCE verifier, which never leaves the machine that
/// started the sign-in.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpOAuthPeerCompleteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iss: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl std::fmt::Debug for McpOAuthPeerCompleteRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthPeerCompleteRequest")
            .field("state", &self.state.as_ref().map(|_| "<redacted>"))
            .field("code", &self.code.as_ref().map(|_| "<redacted>"))
            .field("iss", &self.iss)
            .field("error", &self.error)
            .finish()
    }
}

/// Answer to [McpOAuthPeerCompleteRequest]: the server that is now signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthPeerCompleteResponse {
    pub server: String,
}

/// Error body of every `/api/mcp/oauth/*` route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpOAuthErrorBody {
    pub error: McpOAuthErrorCode,
    pub message: String,
}

impl From<McpOAuthErrorCode> for McpOAuthErrorBody {
    fn from(code: McpOAuthErrorCode) -> Self {
        Self {
            error: code,
            message: code.message().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn login_request_refuses_unknown_fields_and_bad_shapes() {
        let ok: McpOAuthLoginRequest =
            serde_json::from_value(json!({"server": "linear", "scopes": ["read"]})).unwrap();
        assert!(ok.validate().is_ok());
        assert!(
            serde_json::from_value::<McpOAuthLoginRequest>(
                json!({"server": "linear", "clientSecret": "x"})
            )
            .is_err()
        );
        let bad_scope = McpOAuthLoginRequest {
            server: "linear".into(),
            account_id: None,
            account_label: None,
            client_id: None,
            scopes: Some(vec!["a b".into()]),
            return_to_mobile_app: false,
            mobile_scheme: None,
        };
        assert_eq!(bad_scope.validate(), Err(McpOAuthErrorCode::InvalidRequest));
        for bad in ["a\"b", "a\\b", ""] {
            let req = McpOAuthLoginRequest {
                server: "linear".into(),
                account_id: None,
                account_label: None,
                client_id: None,
                scopes: Some(vec![bad.into()]),
                return_to_mobile_app: false,
                mobile_scheme: None,
            };
            assert_eq!(
                req.validate(),
                Err(McpOAuthErrorCode::InvalidRequest),
                "{bad}"
            );
        }
        let bad_name = McpOAuthLoginRequest {
            server: "../x".into(),
            account_id: None,
            account_label: None,
            client_id: None,
            scopes: None,
            return_to_mobile_app: false,
            mobile_scheme: None,
        };
        assert_eq!(bad_name.validate(), Err(McpOAuthErrorCode::InvalidRequest));
    }

    #[test]
    fn connection_wire_shape_is_camel_case_and_sparse() {
        let conn = McpOAuthConnection {
            server: "linear".into(),
            account_id: None,
            account_label: None,
            state: McpOAuthState::NeedsSignIn,
            issuer: None,
            scopes: vec![],
            client: Some(McpOAuthClientKind::Dynamic),
            expires_at_ms: Some(5),
            updated_at_ms: None,
            error: Some(McpOAuthErrorCode::Refresh),
        };
        assert_eq!(
            serde_json::to_value(&conn).unwrap(),
            json!({"server": "linear", "state": "needs_sign_in", "scopes": [], "client": "dynamic",
                   "expiresAtMs": 5, "error": "refresh"})
        );
    }

    #[test]
    fn peer_login_accepts_literal_loopback_with_an_explicit_port() {
        for host in ["127.0.0.1", "[::1]"] {
            for port in [1, 80, 4100, 65535] {
                let req: McpOAuthPeerLoginRequest = serde_json::from_value(json!({
                    "login": {"server": "local"},
                    "redirectUri": format!("http://{host}:{port}/api/mcp/oauth/callback")
                }))
                .unwrap();
                assert_eq!(req.validate(), Ok(()), "{host}:{port}");
            }
        }
    }

    #[test]
    fn a_relayed_sign_in_may_only_return_to_a_loopback_callback() {
        assert!(is_loopback_callback_uri(
            "http://127.0.0.1:4100/api/mcp/oauth/callback"
        ));
        for uri in [
            "http://[::1]/api/mcp/oauth/callback",
            "http://[::1]:/api/mcp/oauth/callback",
            "http://[::1]:0/api/mcp/oauth/callback",
            "http://[::1]:+80/api/mcp/oauth/callback",
            "http://[::1]:65536/api/mcp/oauth/callback",
            "http://[::1]:4100/api/mcp/oauth/callback#fragment",
            "http://[::1]:4100@evil.example/api/mcp/oauth/callback",
            "http://user:pass@[::1]:4100/api/mcp/oauth/callback",
            "http://@[::1]:4100/api/mcp/oauth/callback",
            "http://[::2]:4100/api/mcp/oauth/callback",
            "http://[::ffff:127.0.0.1]:4100/api/mcp/oauth/callback",
            "http://::1:4100/api/mcp/oauth/callback",
            "https://127.0.0.1:4100/api/mcp/oauth/callback",
            "http://localhost:4100/api/mcp/oauth/callback",
            "http://127.0.0.1/api/mcp/oauth/callback",
            "http://127.0.0.1:0/api/mcp/oauth/callback",
            "http://127.0.0.1:99999/api/mcp/oauth/callback",
            "http://127.0.0.1:4100/api/mcp/oauth/callback?x=1",
            "http://127.0.0.1:4100/api/mcp/oauth/callback/",
            "http://127.0.0.1:4100@evil.example/api/mcp/oauth/callback",
            "http://evil.example:4100/api/mcp/oauth/callback",
        ] {
            assert!(!is_loopback_callback_uri(uri), "{uri}");
        }
        let req: McpOAuthPeerLoginRequest = serde_json::from_value(json!({
            "login": {"server": "linear"},
            "redirectUri": "http://127.0.0.1:4100/api/mcp/oauth/callback"
        }))
        .unwrap();
        assert!(req.validate().is_ok());
        let away = McpOAuthPeerLoginRequest {
            redirect_uri: "https://evil.example/cb".into(),
            ..req
        };
        assert_eq!(away.validate(), Err(McpOAuthErrorCode::InvalidRequest));
        let complete = McpOAuthPeerCompleteRequest {
            state: Some("s".into()),
            code: Some("c".into()),
            ..Default::default()
        };
        let shown = format!("{complete:?}");
        assert!(
            !shown.contains("\"c\"") && !shown.contains("\"s\""),
            "{shown}"
        );
    }

    #[test]
    fn gateway_urls_are_loopback_http_with_a_server_name() {
        assert!(is_goat_mcp_gateway_url(
            "http://127.0.0.1:4100/mcp/gateway/linear"
        ));
        assert!(is_goat_mcp_gateway_url(
            "http://localhost:9/mcp/gateway/a-b"
        ));
        assert!(is_goat_mcp_gateway_url("http://[::1]:9/mcp/gateway/x"));
        for url in [
            "https://127.0.0.1:4100/mcp/gateway/linear",
            "http://127.0.0.1/mcp/gateway/linear",
            "http://evil.example:80/mcp/gateway/linear",
            "http://127.0.0.1.evil.example:80/mcp/gateway/linear",
            "http://127.0.0.1:4100/mcp",
            "http://127.0.0.1:4100/mcp/gateway/../x",
            "http://127.0.0.1:4100/mcp/gateway/",
        ] {
            assert!(!is_goat_mcp_gateway_url(url), "{url}");
        }
    }
}
