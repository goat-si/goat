//! The scheme an authenticated admin registration (`POST /api/gateway/webhooks`) asks for.

use goat2_contracts::WebhookIngressConfig;
use serde::Deserialize;

use super::{WebhookEndpoint, WebhookGatewayError, WebhookSecret, WebhookUrlSecret};

/// `github` verifies GitHub's `X-Hub-Signature-256` header; an omitted field means `standard`.
#[derive(Debug, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RegistrationScheme {
    #[default]
    Standard,
    Github,
}

impl WebhookEndpoint {
    /// The endpoint an admin registration creates. A GitHub endpoint takes GitHub's signature
    /// header, prefix and encoding and keeps the caller's id, hold flag and limits.
    pub fn registered(
        config: WebhookIngressConfig,
        secret: WebhookSecret,
        scheme: RegistrationScheme,
    ) -> Self {
        match scheme {
            RegistrationScheme::Standard => Self::new(config, secret),
            RegistrationScheme::Github => {
                let mut endpoint = Self::github(config.webhook_id, secret);
                endpoint.config.held = config.held;
                endpoint.config.replay_window_secs = config.replay_window_secs;
                endpoint.config.max_payload_bytes = config.max_payload_bytes;
                endpoint.config.rate_limit_per_minute = config.rate_limit_per_minute;
                endpoint
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegisterWebhook {
    config: WebhookIngressConfig,
    secret: String,
    #[serde(default)]
    scheme: RegistrationScheme,
    /// The secret path segment senders must use. It implies config.urlSecretRequired.
    #[serde(default)]
    url_secret: Option<String>,
}

/// The endpoint of an authenticated admin registration body. The error names no value.
pub fn parse_registration(body: &[u8]) -> Result<WebhookEndpoint, WebhookGatewayError> {
    const INVALID: WebhookGatewayError =
        WebhookGatewayError::InvalidConfig("invalid webhook registration");
    let input: RegisterWebhook = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if input.config.url_secret_required && input.url_secret.is_none() {
        return Err(INVALID);
    }
    let url_secret = input
        .url_secret
        .as_deref()
        .map(WebhookUrlSecret::new)
        .transpose()?;
    let secret = WebhookSecret::new(input.secret.into_bytes())?;
    Ok(WebhookEndpoint::registered(input.config, secret, input.scheme).with_url_secret(url_secret))
}
