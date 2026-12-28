//! The scheme an authenticated admin registration (`POST /api/gateway/webhooks`) asks for.

use goat2_contracts::WebhookIngressConfig;
use serde::Deserialize;

use super::{
    WebhookAuthScheme, WebhookEndpoint, WebhookEndpointSpec, WebhookGatewayError,
    WebhookIngressGateway, WebhookSecret, WebhookSender, WebhookUrlSecret,
};

/// The service that sends to the endpoint; an omitted field means `standard`. `gitlabToken` is GitLab's secret token:
/// its signing tokens are Standard Webhooks secrets.
#[derive(Debug, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RegistrationScheme {
    #[default]
    Standard,
    Github,
    Slack,
    Stripe,
    Linear,
    GitlabToken,
    Vercel,
}

impl WebhookEndpoint {
    /// The endpoint an admin registration creates. One for a service takes that service's signature
    /// header, prefix and encoding and keeps the caller's id, hold flag and limits.
    pub fn registered(
        config: WebhookIngressConfig,
        secret: WebhookSecret,
        scheme: RegistrationScheme,
    ) -> Self {
        let sender = |sender| Self::for_sender(config.webhook_id.clone(), sender, secret.clone());
        let mut endpoint = match scheme {
            RegistrationScheme::Standard => return Self::new(config, secret),
            RegistrationScheme::Github => Self::github(config.webhook_id.clone(), secret.clone()),
            RegistrationScheme::Slack => Self::slack(config.webhook_id.clone(), secret.clone()),
            RegistrationScheme::Stripe => sender(WebhookSender::Stripe),
            RegistrationScheme::Linear => sender(WebhookSender::Linear),
            RegistrationScheme::GitlabToken => sender(WebhookSender::GitLabToken),
            RegistrationScheme::Vercel => sender(WebhookSender::VercelSha1),
        };
        endpoint.config.held = config.held;
        endpoint.config.replay_window_secs = if scheme == RegistrationScheme::Linear {
            // Linear's window is shorter than the default a caller sends for every scheme.
            config
                .replay_window_secs
                .min(endpoint.config.replay_window_secs)
        } else {
            config.replay_window_secs
        };
        endpoint.config.max_payload_bytes = config.max_payload_bytes;
        endpoint.config.rate_limit_per_minute = config.rate_limit_per_minute;
        endpoint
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

/// Ask for or give up a registered webhook's public address on a relay.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublicRouteRequest {
    public_route: PublicRouteInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublicRouteInput {
    webhook_id: String,
    enabled: bool,
    /// The webhook may later move to another Hub.
    #[serde(default)]
    portable: bool,
    /// The relay may see and forward an Authorization header.
    #[serde(default)]
    forward_bearer: bool,
}

impl WebhookIngressGateway {
    /// [Self::sync_endpoint] for an endpoint of one service: config is that of [WebhookEndpoint::for_sender] with the
    /// caller's hold flag and limits.
    pub fn sync_sender_endpoint(
        &self,
        config: WebhookIngressConfig,
        sender: WebhookSender,
        secret: Option<WebhookSecret>,
    ) -> Result<(), WebhookGatewayError> {
        let spec = WebhookEndpointSpec {
            config,
            scheme: WebhookAuthScheme::Standard,
            timestamp_in_signed_payload: false,
        };
        self.sync_endpoint_as(spec, Some(sender), secret)
    }

    /// Carry out one authenticated admin request: an endpoint registration, or {"publicRoute": {...}} for a registered
    /// one. A new public address is the JSON answer.
    pub fn administer(
        &self,
        body: &[u8],
    ) -> Result<Option<serde_json::Value>, WebhookGatewayError> {
        let Ok(PublicRouteRequest { public_route: ask }) = serde_json::from_slice(body) else {
            self.register_endpoint(parse_registration(body)?)?;
            return Ok(None);
        };
        let storage =
            |e: crate::gateway::store::GatewayStoreError| WebhookGatewayError::Storage(e.kind());
        let store = self
            .store
            .as_ref()
            .ok_or(WebhookGatewayError::InvalidConfig("no gateway store"))?;
        if !ask.enabled {
            store.close_public_route(&ask.webhook_id).map_err(storage)?;
            return Ok(None);
        }
        let route = store
            .open_public_route(&ask.webhook_id, ask.portable, ask.forward_bearer)
            .map_err(storage)?;
        Ok(Some(serde_json::json!({
            "webhookId": route.webhook_id,
            "publicUrl": route.address(),
        })))
    }
}
