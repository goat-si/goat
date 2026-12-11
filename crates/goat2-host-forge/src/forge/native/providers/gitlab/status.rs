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
    cwd: &Path,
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
    let own = json!({ "kind":"gitlab", "label":"GitLab", "executable":"glab", "status": if binary.is_some() { "available" } else { "missing" }, "version":version, "installHint":"Install the GitLab command-line tool (`glab`).", "detail":null, "auth":auth });
    let result = super::super::v1_wire::statuses::list_with(
        shared.prober.as_ref(),
        crate::forge::native::NativeProvider::Gitlab,
        own,
        cwd.to_str(),
    )
    .await?;
    if checked_token
        .as_ref()
        .is_some_and(|token| super::mapping::contains_credential(&result, token.expose()))
    {
        return Err(ForgeError::Transport);
    }
    crate::forge::protocol::validate_providers(result.clone())?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
    use crate::forge::native::providers::v1_wire::statuses::test_support::{Scripted, assert_list};
    use std::sync::Arc;

    #[tokio::test]
    async fn gitlab_returns_the_registry_for_both_cli_states() {
        let token = SecretValue::new("status-test-token");
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("test-account".into()),
                secret_kind: None,
            },
            token.clone(),
        )
        .unwrap();
        for installed in [false, true] {
            let mut backend = super::super::GitLabBackend::for_tests(
                super::super::cli_auth::Glab::at("/nonexistent/goat-test-glab".into()),
            );
            Arc::get_mut(&mut backend.shared).unwrap().prober = Arc::new(Scripted(installed));
            let answer = provider_status(
                &backend.shared,
                Path::new("/"),
                snapshot.identity(),
                Some(token.clone()),
                None,
            )
            .await
            .unwrap();
            assert_list(&answer, "gitlab", installed);
            assert!(!answer.to_string().contains(token.expose()));
        }
    }
}
