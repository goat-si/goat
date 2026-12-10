//! Native `forge.providers` GitLab status; see gitlab.ts `status`.
use super::{GitLabApi, GlError, Shared, cli_auth};
use crate::{
    forge::{DispatchFence, ForgeError, credentials::CredentialIdentity},
    secrets::SecretValue,
};
use serde_json::{Value, json};
use std::path::Path;

/// Native reads use ForgeHttpClient rather than glab, so they do not require the helper's
/// redirect probe; CLI installation is reported independently from HTTP authentication.
pub(crate) async fn provider_status(
    shared: &Shared,
    _cwd: &Path,
    identity: &CredentialIdentity,
    value: Option<SecretValue>,
    fence: Option<&DispatchFence>,
) -> Result<Value, ForgeError> {
    let mut checked_token = value.clone();
    let binary = shared.glab.resolve().await;
    let version = binary.as_ref().and_then(|b| {
        let prefix = b.version.get(..13)?;
        let suffix = b.version.get(13..)?;
        if prefix.eq_ignore_ascii_case("glab version ")
            && (1..=100).contains(&suffix.len())
            && suffix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_. +()-".contains(&c))
        {
            Some(b.version.clone())
        } else {
            None
        }
    });
    let mut auth = json!({"status":"unknown", "account":null, "host":null, "detail":null});
    let parsed = url::Url::parse(identity.origin()).ok();
    let host = parsed.as_ref().and_then(|url| {
        url.host_str().map(|name| match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name.to_owned(),
        })
    });
    if identity.provider() == "gitlab"
        && let (Some(host), Ok(token), Ok(client)) = (
            host,
            shared.token(identity, value).await,
            shared.client(identity.origin()),
        )
    {
        checked_token = Some(token.clone());
        let mut api = GitLabApi::new(client, token.clone(), identity.clone());
        if let Some(fence) = fence {
            api = api.with_fence(fence.clone());
        }
        match api.get_json("user").await {
            Ok(user) => {
                if let Some(account) = user.get("username").and_then(Value::as_str)
                    && cli_auth::valid_account(account, &token, identity.account())
                {
                    auth = json!({"status":"authenticated", "account":account, "host":host, "detail":null});
                }
            }
            Err(GlError::RateLimited { retry_at }) => {
                return Err(ForgeError::RateLimited { retry_at });
            }
            Err(GlError::Http { status: 401 }) => {
                auth =
                    json!({"status":"unauthenticated", "account":null, "host":host, "detail":null})
            }
            Err(_) => {}
        }
    }
    let result = json!([{ "kind":"gitlab", "label":"GitLab", "executable":"glab", "status": if binary.is_some() { "available" } else { "missing" }, "version":version, "installHint":"Install the GitLab command-line tool (`glab`).", "detail":null, "auth":auth }]);
    if checked_token
        .as_ref()
        .is_some_and(|token| super::mapping::contains_credential(&result, token.expose()))
    {
        return Err(ForgeError::Transport);
    }
    crate::forge::protocol::validate_providers(result.clone())?;
    Ok(result)
}
