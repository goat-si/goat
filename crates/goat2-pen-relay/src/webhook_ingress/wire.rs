//! Serde mirrors of the public webhook records in `goat2_contracts::public_webhook`. This crate is layer 3 and
//! takes no contracts dependency, so the shapes are kept equal by parsing the contracts crate's own fixture
//! (`crates/goat2-contracts/src/public_webhook_v1.json`) in this module's tests and in the contracts tests.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// `whpub_` prefix of every opaque token.
pub const TOKEN_PREFIX: &str = "whpub_";
/// Token length: prefix + 43 unpadded base64url characters (32 random bytes).
pub const TOKEN_LEN: usize = 49;
/// Body cap a registration gets when it names none.
pub const DEFAULT_MAX_BODY_BYTES: u32 = 262_144;
/// Largest body cap a registration may name.
pub const MAX_BODY_BYTES: u32 = 10_485_760;
/// `Retry-After` seconds on a retryable `503`.
pub const RETRY_AFTER_SECS: u32 = 5;
/// Longest id a record may carry.
pub const MAX_ID_BYTES: usize = 128;
/// Domain separation tag of the lease-revoked signature (equal to the contracts constant).
pub const LEASE_REVOKED_TAG: &str = "goat2-public-webhook-lease-revoked/v1";
/// Domain separation tag of the bind update signature (equal to the contracts constant).
pub const BIND_UPDATE_TAG: &str = "goat2-public-webhook-bind-update/v1";

/// True when `token` is `whpub_` + exactly 43 base64url characters.
pub fn is_valid_token(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token.strip_prefix(TOKEN_PREFIX).is_some_and(|rest| {
            rest.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// True for an optional URL secret path segment: 16 to 128 unreserved ASCII characters.
pub fn is_valid_url_secret(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

/// Canonical webhook `Host`: lowercase DNS name, no trailing dot, no port except an explicit `:443` (dropped).
/// Refuses IP literals, userinfo, other ports and non-DNS characters (same rules as the contracts crate).
pub fn normalize_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let name = match raw.rsplit_once(':') {
        Some((name, "443")) => name,
        Some(_) => return None,
        None => raw,
    };
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    if name.is_empty() || name.len() > 253 || !name.contains('.') {
        return None;
    }
    for label in name.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
    }
    if name
        .split('.')
        .all(|l| l.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(name)
}

pub(crate) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

/// One public webhook route (mirror of `PublicWebhookRegistration`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Registration {
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_custom_domain_host: Option<String>,
    pub normalized_host: String,
    pub opaque_token: String,
    pub webhook_id: String,
    pub hub_node_id: String,
    pub hub_epoch: u64,
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: u32,
    #[serde(default)]
    pub portable: bool,
    #[serde(default)]
    pub hosted_relay_bearer_opt_in: bool,
}

fn default_max_body_bytes() -> u32 {
    DEFAULT_MAX_BODY_BYTES
}

impl std::fmt::Debug for Registration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The opaque token is a routing credential: never in logs.
        f.debug_struct("Registration")
            .field("account_id", &self.account_id)
            .field("normalized_host", &self.normalized_host)
            .field("opaque_token", &"<redacted>")
            .field("webhook_id", &self.webhook_id)
            .field("hub_node_id", &self.hub_node_id)
            .field("hub_epoch", &self.hub_epoch)
            .field("portable", &self.portable)
            .finish_non_exhaustive()
    }
}

impl Registration {
    /// Every bound the contracts crate checks. Value-free error name.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_id(&self.account_id)
            || !valid_id(&self.webhook_id)
            || !valid_id(&self.hub_node_id)
        {
            return Err("invalid id");
        }
        if !is_valid_token(&self.opaque_token) {
            return Err("invalid token");
        }
        if normalize_host(&self.normalized_host).as_deref() != Some(self.normalized_host.as_str()) {
            return Err("invalid host");
        }
        if let Some(custom) = &self.verified_custom_domain_host
            && normalize_host(custom).as_deref() != Some(self.normalized_host.as_str())
        {
            return Err("invalid host");
        }
        if self.max_body_bytes == 0 || self.max_body_bytes > MAX_BODY_BYTES {
            return Err("invalid body cap");
        }
        if self.hub_epoch == 0 {
            return Err("invalid epoch");
        }
        Ok(())
    }
}

/// One delivery framed to the Hub (mirror of `PublicWebhookDelivery`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Delivery {
    pub webhook_id: String,
    pub hub_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_secret: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub path: String,
    pub query: String,
    pub body_b64: String,
    pub peer_ip: String,
    pub received_at_ms: u64,
}

impl std::fmt::Debug for Delivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Header values, URL secrets and bodies are sender data: never in logs.
        f.debug_struct("Delivery")
            .field("webhook_id", &self.webhook_id)
            .field("hub_epoch", &self.hub_epoch)
            .field("header_names", &self.headers.keys().collect::<Vec<_>>())
            .field("body_b64_len", &self.body_b64.len())
            .finish_non_exhaustive()
    }
}

/// What the Hub answers for one framed delivery (mirror of `WebhookEdgeAck`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeAck {
    Stored,
    Duplicate,
    Rejected(u16),
    HubOffline,
    HubStoreTimeout,
}

/// Signed lease-revoked proof of an old Hub (mirror of `OldHubWebhookLeaseRevoked`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeaseRevoked {
    pub hub_epoch: u64,
    pub node_id: String,
    pub revoked_at_ms: u64,
    pub sig: String,
}

impl LeaseRevoked {
    pub fn signing_bytes(&self) -> Vec<u8> {
        format!(
            "{LEASE_REVOKED_TAG}\n{}\n{}\n{}",
            self.hub_epoch, self.node_id, self.revoked_at_ms
        )
        .into_bytes()
    }
}

/// Signed rebinding from a new Hub (mirror of `WebhookBindUpdate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BindUpdate {
    pub webhook_id: String,
    pub hub_epoch: u64,
    pub hub_node_id: String,
    pub issued_at_ms: u64,
    pub sig: String,
}

impl BindUpdate {
    pub fn signing_bytes(&self) -> Vec<u8> {
        format!(
            "{BIND_UPDATE_TAG}\n{}\n{}\n{}\n{}",
            self.webhook_id, self.hub_epoch, self.hub_node_id, self.issued_at_ms
        )
        .into_bytes()
    }
}
