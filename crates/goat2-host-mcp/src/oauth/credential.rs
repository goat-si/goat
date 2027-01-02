//! The one place that decides what authenticates a request to an external HTTP server: the sign-in's token, the
//! header configured for the server, or nothing for a connector that needs neither.

use std::sync::Arc;

use super::McpOAuthBroker;
use super::net_guard::EndpointPolicy;
use super::refresh::TokenFailure;

/// The `Authorization` header configured for a server, as a session resolved it. Never printed, and redacted from what
/// the server returns while a gateway grant holds it.
pub(crate) struct ConfiguredHeader {
    /// The server's address when the session resolved the header: the only one it is ever sent to.
    url: String,
    value: String,
    _redacted: Vec<goat2_secret_redaction::LiveSecretGroup>,
}

impl ConfiguredHeader {
    pub(super) fn new(url: &str, value: &str) -> Arc<Self> {
        let secret = value.split_once(' ').map_or(value, |(_, rest)| rest.trim());
        Arc::new(Self {
            url: url.to_owned(),
            value: value.to_owned(),
            _redacted: [value, secret]
                .into_iter()
                .filter_map(goat2_secret_redaction::register_live_secret_variants)
                .collect(),
        })
    }

    pub(in crate::oauth) fn has_unresolved_placeholder(&self) -> bool {
        goat2_contracts::contains_unresolved_secret_placeholder(&self.value)
    }
}

/// What a request upstream carries, and the addresses it may go to.
pub(super) struct UpstreamCredential {
    /// The whole `Authorization` value.
    pub(super) authorization: Option<String>,
    /// The access token in it, when there is one: only that can be refreshed.
    pub(super) token: Option<String>,
    pub(super) policy: EndpointPolicy,
}

impl McpOAuthBroker {
    /// The credential for `(server, account_id)` at `upstream_url`. `configured` is the header the calling session holds.
    ///
    /// Only a connector that needs no sign-in goes out without one, and only when it has none: a failure for now or a
    /// changed auth mode is an error, never a request without a credential.
    pub(super) async fn upstream_credential(
        &self,
        server: &str,
        upstream_url: &str,
        account_id: Option<&str>,
        allow_legacy_fallback: bool,
        configured: Option<&ConfiguredHeader>,
        needs_no_sign_in: bool,
    ) -> Result<UpstreamCredential, TokenFailure> {
        let stored_policy =
            || self.endpoint_policy_for_account(server, account_id, allow_legacy_fallback);
        if self.uses_static_header(server) != configured.is_some() {
            return Err(TokenFailure::AuthModeConflict);
        }
        if let Some(header) = configured {
            if header.url != upstream_url {
                return Err(TokenFailure::AuthModeConflict);
            }
            return Ok(UpstreamCredential {
                authorization: Some(header.value.clone()),
                token: None,
                policy: stored_policy().unwrap_or(EndpointPolicy::PUBLIC),
            });
        }
        match self
            .current_token(
                server,
                account_id,
                allow_legacy_fallback,
                Some(upstream_url),
            )
            .await
        {
            Ok(token) => Ok(UpstreamCredential {
                authorization: Some(format!("Bearer {token}")),
                token: Some(token),
                policy: stored_policy()?,
            }),
            Err(TokenFailure::Refused(_)) if needs_no_sign_in => Ok(UpstreamCredential {
                authorization: None,
                token: None,
                policy: EndpointPolicy::PUBLIC,
            }),
            Err(failure) => Err(failure),
        }
    }
}
