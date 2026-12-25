//! A registered webhook endpoint: its presets per signature scheme and the validation of its configuration.

use super::*;

/// Wire-safe endpoint fields accepted by [`WebhookIngressGateway::sync_endpoint`].
#[derive(Debug, Clone)]
pub struct WebhookEndpointSpec {
    pub config: WebhookIngressConfig,
    pub scheme: WebhookAuthScheme,
    pub timestamp_in_signed_payload: bool,
}

/// Registered webhook endpoint pairing wire-safe metadata with its redacted signing secret.
#[derive(Debug, Clone)]
pub struct WebhookEndpoint {
    pub config: WebhookIngressConfig,
    pub secret: WebhookSecret,
    /// When `true` (default for `Standard`, always `true` for `Slack`), HMAC binds the replay
    /// timestamp cryptographically. When `false` under `Standard`, HMAC signs `{raw_body}`
    /// directly while still enforcing the replay-window timestamp header check. Ignored for
    /// `GitHub` (which always signs `{raw_body}` without a timestamp header).
    pub timestamp_in_signed_payload: bool,
    /// Signature verification scheme (`Standard`, `GitHub`, or `Slack`).
    pub scheme: WebhookAuthScheme,
    /// The secret path segment every sender must use, when the endpoint declares one ([Self::with_url_secret]).
    pub url_secret: Option<WebhookUrlSecret>,
}

impl WebhookEndpoint {
    /// Create a webhook endpoint using the configurable `Standard` timestamp-bound HMAC scheme.
    pub fn new(config: WebhookIngressConfig, secret: WebhookSecret) -> Self {
        Self {
            config,
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::Standard,
            url_secret: None,
        }
    }

    /// Create a GitHub webhook endpoint (`X-Hub-Signature-256: sha256=<hex>` over raw body).
    pub fn github(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "X-Hub-Signature-256".to_owned(),
                timestamp_header: "X-GitHub-Delivery".to_owned(),
                signature_prefix: Some("sha256=".to_owned()),
                encoding: WebhookSignatureEncoding::Hex,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: false,
            scheme: WebhookAuthScheme::GitHub,
            url_secret: None,
        }
    }

    /// Create a Slack webhook endpoint (`X-Slack-Signature: v0=<hex>` + `X-Slack-Request-Timestamp`,
    /// HMAC-SHA256 over `"v0:{ts}:{raw_body}"`).
    pub fn slack(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "X-Slack-Signature".to_owned(),
                timestamp_header: "X-Slack-Request-Timestamp".to_owned(),
                signature_prefix: Some("v0=".to_owned()),
                encoding: WebhookSignatureEncoding::Hex,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::Slack,
            url_secret: None,
        }
    }

    /// Create an endpoint that authenticates an HMAC-SHA256 signature over the raw body.
    pub fn body_hmac(
        webhook_id: impl Into<String>,
        secret: WebhookSecret,
        header: String,
        prefix: Option<String>,
        encoding: WebhookSignatureEncoding,
    ) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: header,
                timestamp_header: "x-webhook-timestamp".to_owned(),
                signature_prefix: prefix,
                encoding,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: false,
            scheme: WebhookAuthScheme::BodyHmac,
            url_secret: None,
        }
    }

    /// Create a Standard Webhooks endpoint. Use [`decode_standard_webhooks_secret`] for `whsec_`
    /// encoded secrets.
    pub fn standard_webhooks(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "webhook-signature".to_owned(),
                timestamp_header: "webhook-timestamp".to_owned(),
                signature_prefix: None,
                encoding: WebhookSignatureEncoding::Base64,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::StandardWebhooks,
            url_secret: None,
        }
    }

    /// Create an endpoint authenticated by a path, Bearer, or `X-Webhook-Secret` shared secret.
    pub fn bearer_or_path_secret(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "authorization".to_owned(),
                timestamp_header: "x-webhook-timestamp".to_owned(),
                signature_prefix: None,
                encoding: WebhookSignatureEncoding::Hex,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: false,
            scheme: WebhookAuthScheme::BearerOrPathSecret,
            url_secret: None,
        }
    }

    /// Declare (or with None drop) the secret path segment of this endpoint.
    pub fn with_url_secret(mut self, url_secret: Option<WebhookUrlSecret>) -> Self {
        self.config.url_secret_required = url_secret.is_some();
        self.url_secret = url_secret;
        self
    }

    /// Configure the verification scheme for this endpoint.
    pub fn with_scheme(mut self, scheme: WebhookAuthScheme) -> Self {
        self.scheme = scheme;
        match scheme {
            WebhookAuthScheme::GitHub => self.timestamp_in_signed_payload = false,
            WebhookAuthScheme::Slack => self.timestamp_in_signed_payload = true,
            WebhookAuthScheme::Standard => {}
            WebhookAuthScheme::BodyHmac | WebhookAuthScheme::BearerOrPathSecret => {
                self.timestamp_in_signed_payload = false;
            }
            WebhookAuthScheme::StandardWebhooks => self.timestamp_in_signed_payload = true,
        }
        self
    }

    /// Configure whether the timestamp header value is prepended (`"{timestamp}.{body}"`) to the
    /// HMAC input (applies to `WebhookAuthScheme::Standard`).
    pub fn with_timestamp_in_signed_payload(mut self, enabled: bool) -> Self {
        self.timestamp_in_signed_payload = enabled;
        self
    }
}

pub(crate) fn validate_endpoint(endpoint: &WebhookEndpoint) -> Result<(), WebhookGatewayError> {
    if endpoint.secret.as_bytes().is_empty() {
        return Err(WebhookGatewayError::EmptySecret);
    }
    let cfg = &endpoint.config;
    if cfg.webhook_id.trim().is_empty() || cfg.webhook_id.trim() != cfg.webhook_id {
        return Err(WebhookGatewayError::InvalidConfig(
            "webhook_id must be a non-empty trimmed identifier",
        ));
    }
    if cfg.signature_header.trim().is_empty() || cfg.signature_header.trim() != cfg.signature_header
    {
        return Err(WebhookGatewayError::InvalidConfig(
            "signature_header must be a non-empty trimmed header name",
        ));
    }
    if cfg.timestamp_header.trim().is_empty() || cfg.timestamp_header.trim() != cfg.timestamp_header
    {
        return Err(WebhookGatewayError::InvalidConfig(
            "timestamp_header must be a non-empty trimmed header name",
        ));
    }
    if let Some(prefix) = &cfg.signature_prefix
        && prefix.is_empty()
    {
        return Err(WebhookGatewayError::InvalidConfig(
            "signature_prefix must not be empty when set",
        ));
    }
    if cfg.url_secret_required != endpoint.url_secret.is_some() {
        return Err(WebhookGatewayError::InvalidConfig(
            "url_secret_required and a url secret must be set together",
        ));
    }
    if cfg.url_secret_required && endpoint.scheme == WebhookAuthScheme::BearerOrPathSecret {
        return Err(WebhookGatewayError::InvalidConfig(
            "an endpoint authenticated by its path secret takes no second url secret",
        ));
    }
    match endpoint.scheme {
        WebhookAuthScheme::Standard => {}
        WebhookAuthScheme::GitHub => {
            if cfg.encoding != WebhookSignatureEncoding::Hex {
                return Err(WebhookGatewayError::InvalidConfig(
                    "GitHub webhook scheme requires hex signature encoding",
                ));
            }
            if cfg.signature_prefix.as_deref() != Some("sha256=") {
                return Err(WebhookGatewayError::InvalidConfig(
                    "GitHub webhook scheme requires signature_prefix 'sha256='",
                ));
            }
        }
        WebhookAuthScheme::Slack => {
            if cfg.encoding != WebhookSignatureEncoding::Hex {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Slack webhook scheme requires hex signature encoding",
                ));
            }
            if cfg.signature_prefix.as_deref() != Some("v0=") {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Slack webhook scheme requires signature_prefix 'v0='",
                ));
            }
        }
        WebhookAuthScheme::BodyHmac => {}
        WebhookAuthScheme::StandardWebhooks => {
            if cfg.encoding != WebhookSignatureEncoding::Base64 {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Standard Webhooks scheme requires base64 signature encoding",
                ));
            }
            if cfg.signature_prefix.is_some() {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Standard Webhooks scheme requires no signature prefix",
                ));
            }
        }
        WebhookAuthScheme::BearerOrPathSecret => {}
    }
    if !(MIN_REPLAY_WINDOW_SECS..=MAX_REPLAY_WINDOW_SECS).contains(&cfg.replay_window_secs) {
        return Err(WebhookGatewayError::InvalidConfig(
            "replay_window_secs must be between 10 and 3600",
        ));
    }
    if !(1..=MAX_PAYLOAD_BYTES_CAP).contains(&cfg.max_payload_bytes) {
        return Err(WebhookGatewayError::InvalidConfig(
            "max_payload_bytes must be between 1 and 10485760",
        ));
    }
    if !(1..=MAX_RATE_LIMIT_PER_MINUTE).contains(&cfg.rate_limit_per_minute) {
        return Err(WebhookGatewayError::InvalidConfig(
            "rate_limit_per_minute must be between 1 and 10000",
        ));
    }
    Ok(())
}
