//! PKCE challenge derivation, token response parsing, client authentication formatting, and store
//! error mapping for the MCP OAuth flow.

use goat2_contracts::McpOAuthErrorCode;
use goat2_host_secrets::mcp_oauth_store::{McpOAuthRecord, TokenEndpointAuth};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::fetch::Fetched;
use super::super::net_guard::EndpointPolicy;
use super::super::{McpOAuthBroker, now_ms};

/// Longest account name kept for display.
const ACCOUNT_IDENTITY_MAX_CHARS: usize = 120;

pub(in crate::oauth) fn map_store_error(
    err: goat2_host_secrets::store::StoreError,
) -> McpOAuthErrorCode {
    if err.kind() == "locked" {
        McpOAuthErrorCode::StoreLocked
    } else {
        McpOAuthErrorCode::Store
    }
}

/// RFC 7636 S256 challenge for `verifier`.
pub fn pkce_challenge(verifier: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub(in crate::oauth) struct TokenSet {
    pub(in crate::oauth) access_token: String,
    pub(in crate::oauth) refresh_token: Option<String>,
    pub(in crate::oauth) expires_at_ms: Option<i64>,
    pub(in crate::oauth) scopes: Option<Vec<String>>,
    /// Who signed in, when the server says ([account_identity]).
    pub(super) identity: Option<String>,
}

/// The signed-in account's name for display, from what the token endpoint answered: the email in an
/// OpenID Connect ID token, else a workspace, team or account name beside the tokens. None when the
/// server names nobody. The ID token came straight from the token endpoint over TLS, so its
/// signature adds nothing here (OpenID Connect Core 3.1.3.7). It is not stored and decides nothing.
fn account_identity(body: &Value) -> Option<String> {
    use base64::Engine as _;
    let claims: Option<Value> = body
        .get("id_token")
        .and_then(Value::as_str)
        .and_then(|jwt| jwt.split('.').nth(1))
        .and_then(|part| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(part.trim_end_matches('='))
                .ok()
        })
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let in_claims = ["/email", "/preferred_username", "/name"]
        .iter()
        .filter_map(|path| claims.as_ref()?.pointer(path));
    let in_body = [
        "/email",
        "/user/email",
        "/owner/user/person/email",
        "/workspace_name",
        "/team/name",
        "/organization/name",
        "/user/name",
    ]
    .iter()
    .filter_map(|path| body.pointer(path));
    in_claims
        .chain(in_body)
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|name| {
            !name.is_empty()
                && name.chars().count() <= ACCOUNT_IDENTITY_MAX_CHARS
                && !name.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

pub(in crate::oauth) fn parse_token_response(resp: &Fetched) -> Option<TokenSet> {
    if !resp.ok() {
        return None;
    }
    let body = resp.json()?;
    let access_token = body.get("access_token")?.as_str()?.to_owned();
    if access_token.is_empty() || access_token.contains(['\r', '\n']) {
        return None;
    }
    if let Some(kind) = body.get("token_type").and_then(Value::as_str)
        && !kind.eq_ignore_ascii_case("bearer")
    {
        return None;
    }
    let expires_at_ms = body
        .get("expires_in")
        .and_then(Value::as_i64)
        .map(|secs| now_ms().saturating_add(secs.max(0).saturating_mul(1000)));
    Some(TokenSet {
        access_token,
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        expires_at_ms,
        scopes: body.get("scope").and_then(Value::as_str).map(|s| {
            s.split(' ')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect()
        }),
        identity: account_identity(&body),
    })
}

/// Whether the server says that it does not know the client (RFC 6749 section 5.2). It looks at nothing else of the
/// request then: a code or refresh token in it is not used up.
pub(in crate::oauth) fn client_unknown(resp: &Fetched) -> bool {
    matches!(resp.status, 400 | 401)
        && resp
            .json()
            .is_some_and(|body| body["error"] == "invalid_client")
}

/// The endpoint policy a record was signed in under.
pub(in crate::oauth) fn policy_of(rec: &McpOAuthRecord) -> EndpointPolicy {
    EndpointPolicy {
        allow_private: rec.allow_private_endpoints,
        allow_loopback: rec.allow_loopback_endpoints,
    }
}

impl McpOAuthBroker {
    pub(in crate::oauth) fn client_auth<'a>(
        client_id: &'a str,
        secret: Option<&'a str>,
        auth: TokenEndpointAuth,
        form: &mut Vec<(&'a str, &'a str)>,
    ) -> Option<(&'a str, &'a str)> {
        match (auth, secret) {
            (TokenEndpointAuth::ClientSecretBasic, Some(secret)) => Some((client_id, secret)),
            (TokenEndpointAuth::ClientSecretPost, Some(secret)) => {
                form.push(("client_id", client_id));
                form.push(("client_secret", secret));
                None
            }
            _ => {
                form.push(("client_id", client_id));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pkce_s256_matches_rfc_7636_appendix_b() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    fn id_token_with(claims: Value) -> String {
        use base64::Engine as _;
        let part = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
        format!("e30.{part}.sig")
    }

    #[test]
    fn the_account_name_comes_only_from_what_the_server_said() {
        let named = |body: Value| account_identity(&body);
        assert_eq!(
            named(
                json!({"id_token": id_token_with(json!({"email": "a@example.com", "name": "A"}))})
            )
            .as_deref(),
            Some("a@example.com")
        );
        assert_eq!(
            named(json!({"workspace_name": " Acme "})).as_deref(),
            Some("Acme")
        );
        assert_eq!(
            named(json!({"access_token": "at-secret", "refresh_token": "rt-secret"})),
            None
        );
        for unusable in [
            json!({"id_token": "not-a-token"}),
            json!({"email": ""}),
            json!({"email": 7}),
            json!({"email": "a\nb"}),
            json!({"workspace_name": "x".repeat(ACCOUNT_IDENTITY_MAX_CHARS + 1)}),
        ] {
            assert_eq!(named(unusable), None);
        }
    }
}
