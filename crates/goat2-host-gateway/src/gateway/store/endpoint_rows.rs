//! Webhook endpoint rows: how an endpoint reads back from SQLite and the file secret store, and how its scheme is
//! written.

use super::*;
use crate::gateway::webhooks::{PreviousSecret, WebhookSender};

const SELECT_ENDPOINTS: &str = "SELECT webhook_id, scheme, signature_header, timestamp_header, signature_prefix, \
     encoding, replay_window_secs, max_payload_bytes, rate_limit_per_minute, held, \
     timestamp_in_signed_payload, secret_ref, auth_mode, \
     (SELECT u.secret_ref FROM webhook_url_secrets u WHERE u.webhook_id = webhook_endpoints.webhook_id), \
     previous_secret_ref, grace_until_ms \
     FROM webhook_endpoints WHERE ?1 IS NULL OR webhook_id = ?1";

struct EndpointRow {
    config: WebhookIngressConfig,
    encoding: String,
    limits: [i64; 3],
    scheme: String,
    auth_mode: Option<String>,
    timestamp_in_signed_payload: bool,
    secret_ref: String,
    url_secret_ref: Option<String>,
    previous_secret_ref: Option<String>,
    grace_until_ms: Option<i64>,
}

fn read_rows(
    conn: &Connection,
    webhook_id: Option<&str>,
) -> Result<Vec<EndpointRow>, GatewayStoreError> {
    let read = || -> Result<Vec<EndpointRow>, rusqlite::Error> {
        conn.prepare(SELECT_ENDPOINTS)?
            .query_map(params![webhook_id], |row| {
                Ok(EndpointRow {
                    config: WebhookIngressConfig {
                        webhook_id: row.get(0)?,
                        signature_header: row.get(2)?,
                        timestamp_header: row.get(3)?,
                        signature_prefix: row.get(4)?,
                        encoding: WebhookSignatureEncoding::Hex,
                        replay_window_secs: 0,
                        max_payload_bytes: 0,
                        rate_limit_per_minute: 0,
                        held: row.get::<_, i64>(9)? != 0,
                        url_secret_required: false,
                    },
                    encoding: row.get(5)?,
                    limits: [row.get(6)?, row.get(7)?, row.get(8)?],
                    scheme: row.get(1)?,
                    auth_mode: row.get(12)?,
                    timestamp_in_signed_payload: row.get::<_, i64>(10)? != 0,
                    secret_ref: row.get(11)?,
                    url_secret_ref: row.get(13)?,
                    previous_secret_ref: row.get(14)?,
                    grace_until_ms: row.get(15)?,
                })
            })?
            .collect()
    };
    read().map_err(|_| GatewayStoreError::Sqlite)
}

impl GatewayStore {
    /// Load all persisted webhook endpoints. One with a scheme this build does not know is skipped.
    pub fn load_webhook_endpoints(&self) -> Result<Vec<WebhookEndpoint>, GatewayStoreError> {
        let rows = {
            let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            read_rows(&conn, None)?
        };
        let mut out = Vec::new();
        for row in rows {
            if decode_webhook_auth(&row.scheme, row.auth_mode.as_deref()).is_err() {
                tracing::warn!(
                    webhook_id = %row.config.webhook_id,
                    "skipping webhook endpoint with unknown scheme or auth mode"
                );
                continue;
            }
            out.push(self.endpoint_of(row)?);
        }
        Ok(out)
    }

    /// Load one persisted webhook endpoint (with its secret), or None.
    pub fn load_webhook_endpoint(
        &self,
        webhook_id: &str,
    ) -> Result<Option<WebhookEndpoint>, GatewayStoreError> {
        let row = {
            let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            read_rows(&conn, Some(webhook_id))?.pop()
        };
        row.map(|row| self.endpoint_of(row)).transpose()
    }

    fn endpoint_of(&self, row: EndpointRow) -> Result<WebhookEndpoint, GatewayStoreError> {
        const LIMIT: GatewayStoreError = GatewayStoreError::CorruptData("invalid endpoint limit");
        let (scheme, sender) = decode_webhook_auth(&row.scheme, row.auth_mode.as_deref())?;
        let secret = self
            .secrets
            .get(&row.secret_ref)
            .map_err(|_| GatewayStoreError::Io)?
            .ok_or(GatewayStoreError::CorruptData("missing webhook secret"))?;
        let secret = WebhookSecret::new(secret)
            .map_err(|_| GatewayStoreError::CorruptData("empty webhook secret"))?;
        let [window, payload, rate] = row.limits.map(u32::try_from);
        let config = WebhookIngressConfig {
            encoding: decode_signature_encoding(&row.encoding)?,
            replay_window_secs: window.map_err(|_| LIMIT)?,
            max_payload_bytes: payload.map_err(|_| LIMIT)?,
            rate_limit_per_minute: rate.map_err(|_| LIMIT)?,
            ..row.config
        };
        // A previous secret that can not be read only ends its grace: the current one keeps working.
        let previous = row
            .previous_secret_ref
            .zip(row.grace_until_ms.and_then(|ms| u64::try_from(ms).ok()))
            .and_then(|(secret_ref, grace_until_ms)| {
                let bytes = self.secrets.get(&secret_ref).ok().flatten()?;
                Some(PreviousSecret {
                    secret: WebhookSecret::new(bytes).ok()?,
                    grace_until_ms,
                })
            });
        Ok(WebhookEndpoint {
            config,
            secret,
            timestamp_in_signed_payload: row.timestamp_in_signed_payload,
            scheme,
            sender,
            url_secret: None,
            previous,
        }
        .with_url_secret(self.read_url_secret(row.url_secret_ref)?))
    }
}

/// The scheme column. Schemes added later than these three are stored as standard plus an auth mode, so a build that
/// does not know one skips the endpoint instead of verifying it by other rules.
pub(in crate::gateway) fn encode_webhook_scheme(scheme: WebhookAuthScheme) -> &'static str {
    match scheme {
        WebhookAuthScheme::GitHub => "github",
        WebhookAuthScheme::Slack => "slack",
        WebhookAuthScheme::Standard
        | WebhookAuthScheme::BodyHmac
        | WebhookAuthScheme::StandardWebhooks
        | WebhookAuthScheme::BearerOrPathSecret => "standard",
    }
}

pub(in crate::gateway) fn encode_webhook_auth_mode(
    scheme: WebhookAuthScheme,
    sender: Option<WebhookSender>,
) -> Option<&'static str> {
    if let Some(sender) = sender {
        return Some(match sender {
            WebhookSender::Stripe => "stripe",
            WebhookSender::Linear => "linear",
            WebhookSender::GitLabToken => "gitlab_token",
            WebhookSender::VercelSha1 => "vercel_sha1",
        });
    }
    match scheme {
        WebhookAuthScheme::Standard | WebhookAuthScheme::GitHub | WebhookAuthScheme::Slack => None,
        WebhookAuthScheme::BodyHmac => Some("body_hmac"),
        WebhookAuthScheme::StandardWebhooks => Some("standard_webhooks"),
        WebhookAuthScheme::BearerOrPathSecret => Some("bearer_or_path_secret"),
    }
}

/// The scheme and sender from the scheme and auth_mode columns.
pub(in crate::gateway) fn decode_webhook_auth(
    scheme: &str,
    auth_mode: Option<&str>,
) -> Result<(WebhookAuthScheme, Option<WebhookSender>), GatewayStoreError> {
    let persisted = match scheme {
        "standard" => WebhookAuthScheme::Standard,
        "github" => WebhookAuthScheme::GitHub,
        "slack" => WebhookAuthScheme::Slack,
        _ => return Err(GatewayStoreError::CorruptData("unknown webhook scheme")),
    };
    Ok(match auth_mode {
        None => (persisted, None),
        Some("body_hmac") => (WebhookAuthScheme::BodyHmac, None),
        Some("standard_webhooks") => (WebhookAuthScheme::StandardWebhooks, None),
        Some("bearer_or_path_secret") => (WebhookAuthScheme::BearerOrPathSecret, None),
        Some("stripe") => (persisted, Some(WebhookSender::Stripe)),
        Some("linear") => (persisted, Some(WebhookSender::Linear)),
        Some("gitlab_token") => (persisted, Some(WebhookSender::GitLabToken)),
        Some("vercel_sha1") => (persisted, Some(WebhookSender::VercelSha1)),
        Some(_) => return Err(GatewayStoreError::CorruptData("unknown webhook auth mode")),
    })
}

pub(in crate::gateway) fn encode_signature_encoding(
    encoding: WebhookSignatureEncoding,
) -> &'static str {
    match encoding {
        WebhookSignatureEncoding::Hex => "hex",
        WebhookSignatureEncoding::Base64 => "base64",
    }
}

fn decode_signature_encoding(raw: &str) -> Result<WebhookSignatureEncoding, GatewayStoreError> {
    match raw {
        "hex" => Ok(WebhookSignatureEncoding::Hex),
        "base64" => Ok(WebhookSignatureEncoding::Base64),
        _ => Err(GatewayStoreError::CorruptData("unknown signature encoding")),
    }
}
