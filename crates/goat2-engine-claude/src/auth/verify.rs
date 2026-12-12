//! Authoritative remote verification for Claude `api-key` (`ANTHROPIC_API_KEY`) and `setup-token`
//! (`CLAUDE_CODE_OAUTH_TOKEN`) credentials BEFORE committing them to `provider-secrets.json`.
//!
//! `claude auth status` alone only checks whether an env var is non-empty and reports
//! `loggedIn: true` even for arbitrary fake values, so verification queries Anthropic's
//! zero-token `/v1/models` endpoint directly with redirects disabled.

use std::time::Duration;

use super::{ANTHROPIC_API_KEY_ENV, CLAUDE_OAUTH_TOKEN_ENV};

const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const CLAUDE_OAUTH_BETA: &str = "oauth-2025-04-20";
const VERIFY_TIMEOUT: Duration = Duration::from_secs(10);

fn resolve_models_endpoint(
    launch_env: &[(String, String)],
    test_base_url: Option<&str>,
) -> Result<String, String> {
    if let Some(raw) = test_base_url {
        let trimmed = raw.trim().trim_end_matches('/');
        let parsed = url::Url::parse(trimmed)
            .map_err(|_| "Invalid Anthropic verification endpoint.".to_owned())?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("Invalid Anthropic verification endpoint.".to_owned());
        }
        return Ok(format!("{trimmed}/v1/models"));
    }

    let configured = launch_env
        .iter()
        .rev()
        .find(|(k, _)| k == "ANTHROPIC_BASE_URL")
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty());

    let base = match configured {
        Some(raw) => {
            let parsed = url::Url::parse(raw).map_err(|_| {
                "ANTHROPIC_BASE_URL must be a valid https:// URL to verify credentials.".to_owned()
            })?;
            if parsed.scheme() != "https"
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.host_str().is_none()
            {
                return Err(
                    "ANTHROPIC_BASE_URL must be a valid https:// URL without credentials."
                        .to_owned(),
                );
            }
            raw.trim_end_matches('/')
        }
        None => DEFAULT_ANTHROPIC_BASE_URL,
    };

    Ok(format!("{base}/v1/models"))
}

/// Verify a candidate `ANTHROPIC_API_KEY` or `CLAUDE_CODE_OAUTH_TOKEN` against Anthropic's
/// `/v1/models` endpoint without following redirects. Never echoes the candidate secret.
pub(super) async fn verify_claude_credential(
    env_name: &str,
    secret: &str,
    launch_env: &[(String, String)],
    test_base_url: Option<&str>,
) -> Result<(), String> {
    if secret.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("The credential contains invalid whitespace or control characters.".to_owned());
    }
    let endpoint = resolve_models_endpoint(launch_env, test_base_url)?;
    let client = reqwest::Client::builder()
        .timeout(VERIFY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "Could not start credential verification. Try again.".to_owned())?;

    let mut req = client
        .get(&endpoint)
        .header("anthropic-version", ANTHROPIC_VERSION);
    match env_name {
        ANTHROPIC_API_KEY_ENV => {
            req = req.header("x-api-key", secret);
        }
        CLAUDE_OAUTH_TOKEN_ENV => {
            req = req
                .bearer_auth(secret)
                .header("anthropic-beta", CLAUDE_OAUTH_BETA);
        }
        _ => {
            return Err("Unsupported Claude credential type.".to_owned());
        }
    }

    let response = req.send().await.map_err(|_| {
        "Could not reach Anthropic to verify the credentials. Check network connectivity and try again."
            .to_owned()
    })?;

    if response.status().is_success() {
        Ok(())
    } else if response.status().is_redirection() {
        Err("Anthropic verification refused an HTTP redirect.".to_owned())
    } else if matches!(response.status().as_u16(), 401 | 403) {
        Err(
            "Anthropic rejected the provided credentials. Check the value and try again."
                .to_owned(),
        )
    } else {
        Err("Anthropic could not verify the credentials right now. Try again.".to_owned())
    }
}
