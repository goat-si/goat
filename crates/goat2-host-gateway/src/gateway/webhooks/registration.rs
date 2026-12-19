//! The scheme an authenticated admin registration (`POST /api/gateway/webhooks`) asks for.

use goat2_contracts::WebhookIngressConfig;
use serde::Deserialize;

use super::{WebhookEndpoint, WebhookSecret};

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
