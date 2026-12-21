//! Public webhook ingress (Backlog B-02, Stage 1): what the Pen relay's isolated webhook edge, the
//! Hub's gateway and the Auto-Hub webhook transfer exchange. Devlog:
//! `docs/design/devlog/2026-12-18-bot-sprint-w2-b02-public-webhook-ingress.md`.
//!
//! Peer and relay wire only: no UI client reads these records, so they have no TypeScript binding (like
//! [`crate::pool_replica`]). The relay crate (`goat2-pen-relay`, layer 3, no contracts dependency) keeps a
//! serde mirror of [`PublicWebhookRegistration`], [`PublicWebhookDelivery`] and [`WebhookEdgeAck`] and both
//! crates parse the same fixture file (`src/public_webhook_v1.json`), so the shapes cannot drift.
//!
//! Signing secrets (HMAC keys) never appear here: they stay on the Hub, and the Auto-Hub transfer moves them only
//! sealed to the target Hub peer's X25519 key ([`SealedWebhookSecret`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Prefix of every opaque public webhook token.
pub const PUBLIC_WEBHOOK_TOKEN_PREFIX: &str = "whpub_";
/// Random bytes behind a token (CSPRNG), before base64url encoding.
pub const PUBLIC_WEBHOOK_TOKEN_RANDOM_BYTES: usize = 32;
/// Token length: the prefix plus 43 unpadded base64url characters.
pub const PUBLIC_WEBHOOK_TOKEN_LEN: usize = 49;
/// Body cap a registration gets when it names none.
pub const PUBLIC_WEBHOOK_DEFAULT_MAX_BODY_BYTES: u32 = 262_144;
/// The largest body cap a registration may name (equal to the gateway's `MAX_PAYLOAD_BYTES_CAP`).
pub const PUBLIC_WEBHOOK_MAX_BODY_BYTES: u32 = 10_485_760;
/// How long the edge waits for the Hub's durable SQLite commit before it answers `504`.
pub const PUBLIC_WEBHOOK_DEFAULT_STORE_DEADLINE_MS: u32 = 5_000;
/// Lower bound of the store deadline setting.
pub const PUBLIC_WEBHOOK_MIN_STORE_DEADLINE_MS: u32 = 2_000;
/// Upper bound of the store deadline setting.
pub const PUBLIC_WEBHOOK_MAX_STORE_DEADLINE_MS: u32 = 10_000;
/// `Retry-After` seconds on every retryable `503` (Hub offline, migrating hold, full outbox).
pub const PUBLIC_WEBHOOK_RETRY_AFTER_SECS: u32 = 5;
/// Longest id (account, node, webhook, transfer) a record may carry.
pub const PUBLIC_WEBHOOK_MAX_ID_BYTES: usize = 128;
/// Longest optional URL secret path segment.
pub const PUBLIC_WEBHOOK_MAX_URL_SECRET_BYTES: usize = 128;

/// Domain separation tag of [`OldHubWebhookLeaseRevoked::signing_bytes`].
pub const WEBHOOK_LEASE_REVOKED_TAG: &str = "goat2-public-webhook-lease-revoked/v1";
/// Domain separation tag of [`WebhookBindUpdate::signing_bytes`].
pub const WEBHOOK_BIND_UPDATE_TAG: &str = "goat2-public-webhook-bind-update/v1";

/// Why a public webhook record was refused. Value-free: never echoes a token, secret or host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublicWebhookError {
    Token,
    Host,
    Id(&'static str),
    BodyCap,
    StoreDeadline,
    UrlSecret,
    Epoch,
}

impl std::fmt::Display for PublicWebhookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Token => f.write_str("invalid public webhook token"),
            Self::Host => f.write_str("invalid public webhook host"),
            Self::Id(field) => write!(f, "invalid public webhook {field}"),
            Self::BodyCap => f.write_str("public webhook body cap out of range"),
            Self::StoreDeadline => f.write_str("public webhook store deadline out of range"),
            Self::UrlSecret => f.write_str("invalid public webhook URL secret"),
            Self::Epoch => f.write_str("public webhook hub epoch must be positive"),
        }
    }
}

impl std::error::Error for PublicWebhookError {}

/// True when `token` is `whpub_` followed by exactly 43 unpadded base64url characters.
pub fn is_valid_public_webhook_token(token: &str) -> bool {
    let Some(rest) = token.strip_prefix(PUBLIC_WEBHOOK_TOKEN_PREFIX) else {
        return false;
    };
    token.len() == PUBLIC_WEBHOOK_TOKEN_LEN
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Canonical form of a webhook `Host`: lowercase ASCII DNS name, no trailing dot, no port except an explicit
/// `:443` (which is dropped). IP literals, userinfo, other ports and non-DNS characters are refused.
pub fn normalize_webhook_host(raw: &str) -> Option<String> {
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
    // A dotted all-numeric name is an IPv4 literal, not a domain the owner verified.
    if name
        .split('.')
        .all(|l| l.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some(name)
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= PUBLIC_WEBHOOK_MAX_ID_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

/// True for an optional URL secret path segment: 16 to 128 unreserved ASCII characters.
pub fn is_valid_url_secret(value: &str) -> bool {
    (16..=PUBLIC_WEBHOOK_MAX_URL_SECRET_BYTES).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
}

/// One public webhook route the relay edge serves: the atomic registration unit. The relay accepts a
/// registration only when `hub_epoch` is newer than the one it holds for the token and the account is entitled.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicWebhookRegistration {
    /// The account the relay checks the hosted-webhook entitlement of.
    pub account_id: String,
    /// The owner-verified custom domain, as typed; `None` on the relay's shared webhook domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_custom_domain_host: Option<String>,
    /// The `Host` a request must carry ([`normalize_webhook_host`] form).
    pub normalized_host: String,
    /// `whpub_` + 43 base64url characters; the only path component a sender needs.
    pub opaque_token: String,
    /// The Hub-side gateway endpoint id the delivery is verified against.
    pub webhook_id: String,
    /// The node that serves this webhook now (the Hub, or the pinned machine for a machine-local webhook).
    pub hub_node_id: String,
    /// Monotonic fence: a relay refuses a registration or bind update at or below the epoch it holds.
    pub hub_epoch: u64,
    /// Body cap (bytes), [`PUBLIC_WEBHOOK_DEFAULT_MAX_BODY_BYTES`] by default.
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: u32,
    /// `false` (default): the webhook is pinned to `hub_node_id` and an offline pin answers
    /// `503 hub_webhook_pinned_offline`; `true` only after explicit owner consent to portable webhooks.
    #[serde(default)]
    pub portable: bool,
    /// Bearer-authenticated routes forwarded through the hosted relay need this explicit opt-in.
    #[serde(default)]
    pub hosted_relay_bearer_opt_in: bool,
}

fn default_max_body_bytes() -> u32 {
    PUBLIC_WEBHOOK_DEFAULT_MAX_BODY_BYTES
}

impl std::fmt::Debug for PublicWebhookRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The opaque token is a routing credential: never in logs.
        f.debug_struct("PublicWebhookRegistration")
            .field("account_id", &self.account_id)
            .field("normalized_host", &self.normalized_host)
            .field("opaque_token", &"<redacted>")
            .field("webhook_id", &self.webhook_id)
            .field("hub_node_id", &self.hub_node_id)
            .field("hub_epoch", &self.hub_epoch)
            .field("max_body_bytes", &self.max_body_bytes)
            .field("portable", &self.portable)
            .field(
                "hosted_relay_bearer_opt_in",
                &self.hosted_relay_bearer_opt_in,
            )
            .finish_non_exhaustive()
    }
}

impl PublicWebhookRegistration {
    /// Check every bound; a relay or Hub refuses a registration that fails.
    pub fn validate(&self) -> Result<(), PublicWebhookError> {
        if !valid_id(&self.account_id) {
            return Err(PublicWebhookError::Id("account_id"));
        }
        if !valid_id(&self.webhook_id) {
            return Err(PublicWebhookError::Id("webhook_id"));
        }
        if !valid_id(&self.hub_node_id) {
            return Err(PublicWebhookError::Id("hub_node_id"));
        }
        if !is_valid_public_webhook_token(&self.opaque_token) {
            return Err(PublicWebhookError::Token);
        }
        if normalize_webhook_host(&self.normalized_host).as_deref()
            != Some(self.normalized_host.as_str())
        {
            return Err(PublicWebhookError::Host);
        }
        if let Some(custom) = &self.verified_custom_domain_host
            && normalize_webhook_host(custom).as_deref() != Some(self.normalized_host.as_str())
        {
            return Err(PublicWebhookError::Host);
        }
        if self.max_body_bytes == 0 || self.max_body_bytes > PUBLIC_WEBHOOK_MAX_BODY_BYTES {
            return Err(PublicWebhookError::BodyCap);
        }
        if self.hub_epoch == 0 {
            return Err(PublicWebhookError::Epoch);
        }
        Ok(())
    }
}

/// Check an edge store deadline setting (no clamping: out of range is refused).
pub fn validate_store_deadline_ms(ms: u32) -> Result<u32, PublicWebhookError> {
    if (PUBLIC_WEBHOOK_MIN_STORE_DEADLINE_MS..=PUBLIC_WEBHOOK_MAX_STORE_DEADLINE_MS).contains(&ms) {
        Ok(ms)
    } else {
        Err(PublicWebhookError::StoreDeadline)
    }
}

/// Where a webhook's ingress stands on the Hub side: what the Hub publishes for its relay binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicWebhookBindingState {
    /// Deliveries flow to `hub_node_id`.
    Active,
    /// Ingress hold during an Auto-Hub transfer: the edge answers `503` + `Retry-After`.
    Migrating,
}

/// The Hub's record of one public webhook binding (gateway side of a [`PublicWebhookRegistration`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicWebhookBinding {
    pub registration: PublicWebhookRegistration,
    pub state: PublicWebhookBindingState,
}

/// One delivery the relay edge frames to the Hub over Pen. The body is base64url (no padding). `peer_ip` is the
/// verified TCP peer of the edge connection; a caller's `X-Forwarded-For` is never consulted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublicWebhookDelivery {
    pub webhook_id: String,
    pub hub_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_secret: Option<String>,
    /// Lowercase header names, one value each (the edge refuses duplicates).
    pub headers: BTreeMap<String, String>,
    pub path: String,
    pub query: String,
    pub body_b64: String,
    pub peer_ip: String,
    pub received_at_ms: u64,
}

impl std::fmt::Debug for PublicWebhookDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Header values, the URL secret, the query and the body are sender data and credentials: names and sizes
        // only.
        f.debug_struct("PublicWebhookDelivery")
            .field("webhook_id", &self.webhook_id)
            .field("hub_epoch", &self.hub_epoch)
            .field("has_url_secret", &self.url_secret.is_some())
            .field("header_names", &self.headers.keys().collect::<Vec<_>>())
            .field("query_len", &self.query.len())
            .field("body_b64_len", &self.body_b64.len())
            .field("received_at_ms", &self.received_at_ms)
            .finish_non_exhaustive()
    }
}

/// What the Hub (or the edge on its own) answers for one framed delivery. The edge waits only for the Hub's
/// durable SQLite commit of the delivery, never for any bot work it triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookEdgeAck {
    /// Durably committed to the Hub's outbox: `200`.
    Stored,
    /// Already committed within the replay window (incl. the 72h signature-only window): `409`.
    Duplicate,
    /// The Hub refused it with this HTTP status (`400`, `401`, `404`, `413`, `429`, or `503` for a full
    /// outbox or held endpoint).
    Rejected(u16),
    /// No live uplink to the Hub, or an ingress hold: `503` + `Retry-After`.
    HubOffline,
    /// The uplink is live but the commit did not arrive within the store deadline: `504`, retryable.
    HubStoreTimeout,
}

impl WebhookEdgeAck {
    /// The HTTP status the edge answers with.
    pub const fn http_status(self) -> u16 {
        match self {
            Self::Stored => 200,
            Self::Duplicate => 409,
            Self::Rejected(status) => status,
            Self::HubOffline => 503,
            Self::HubStoreTimeout => 504,
        }
    }

    /// Whether a sender should retry the same delivery later.
    pub const fn retryable(self) -> bool {
        matches!(
            self,
            Self::HubOffline | Self::HubStoreTimeout | Self::Rejected(429 | 503)
        )
    }
}

/// Signed proof that the old Hub gave up its webhook lease (Auto-Hub transfer step 1). `sig` is the old Hub
/// node's Ed25519 signature over [`Self::signing_bytes`], base64url without padding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OldHubWebhookLeaseRevoked {
    pub hub_epoch: u64,
    pub node_id: String,
    pub revoked_at_ms: u64,
    pub sig: String,
}

impl OldHubWebhookLeaseRevoked {
    /// The exact bytes the signature covers.
    pub fn signing_bytes(hub_epoch: u64, node_id: &str, revoked_at_ms: u64) -> Vec<u8> {
        format!("{WEBHOOK_LEASE_REVOKED_TAG}\n{hub_epoch}\n{node_id}\n{revoked_at_ms}").into_bytes()
    }
}

/// Signed rebinding the new Hub publishes to the relay when it activates a transfer (`hub_epoch` = old + 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookBindUpdate {
    pub webhook_id: String,
    pub hub_epoch: u64,
    pub hub_node_id: String,
    pub issued_at_ms: u64,
    pub sig: String,
}

impl WebhookBindUpdate {
    /// The exact bytes the signature covers.
    pub fn signing_bytes(
        webhook_id: &str,
        hub_epoch: u64,
        hub_node_id: &str,
        issued_at_ms: u64,
    ) -> Vec<u8> {
        format!(
            "{WEBHOOK_BIND_UPDATE_TAG}\n{webhook_id}\n{hub_epoch}\n{hub_node_id}\n{issued_at_ms}"
        )
        .into_bytes()
    }
}

/// A webhook signing secret sealed to one Hub peer's X25519 (Noise static) public key: an ephemeral X25519 key,
/// a 12-byte nonce and the ChaCha20-Poly1305 ciphertext, each base64url without padding.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SealedWebhookSecret {
    pub recipient_node_id: String,
    pub ephemeral_public: String,
    pub nonce: String,
    pub ciphertext: String,
}

impl std::fmt::Debug for SealedWebhookSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedWebhookSecret")
            .field("recipient_node_id", &self.recipient_node_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("public_webhook_v1.json");

    fn token() -> String {
        format!("{PUBLIC_WEBHOOK_TOKEN_PREFIX}{}", "A".repeat(43))
    }

    fn registration() -> PublicWebhookRegistration {
        PublicWebhookRegistration {
            account_id: "acct-1".into(),
            verified_custom_domain_host: Some("Hooks.Example.COM.".into()),
            normalized_host: "hooks.example.com".into(),
            opaque_token: token(),
            webhook_id: "scheduled-task:hook".into(),
            hub_node_id: "node-a".into(),
            hub_epoch: 7,
            max_body_bytes: PUBLIC_WEBHOOK_DEFAULT_MAX_BODY_BYTES,
            portable: false,
            hosted_relay_bearer_opt_in: false,
        }
    }

    #[test]
    fn token_shape_is_prefix_plus_43_base64url_chars() {
        assert!(is_valid_public_webhook_token(&token()));
        assert_eq!(token().len(), PUBLIC_WEBHOOK_TOKEN_LEN);
        assert!(!is_valid_public_webhook_token(&format!(
            "whpub_{}",
            "A".repeat(42)
        )));
        assert!(!is_valid_public_webhook_token(&format!(
            "whpub_{}=",
            "A".repeat(42)
        )));
        assert!(!is_valid_public_webhook_token(&format!(
            "whsec_{}",
            "A".repeat(43)
        )));
        assert!(!is_valid_public_webhook_token(&format!(
            "whpub_{}/",
            "A".repeat(42)
        )));
    }

    #[test]
    fn host_normalization_is_strict() {
        assert_eq!(
            normalize_webhook_host("Hooks.Example.COM.").as_deref(),
            Some("hooks.example.com")
        );
        assert_eq!(
            normalize_webhook_host("hooks.example.com:443").as_deref(),
            Some("hooks.example.com")
        );
        for bad in [
            "hooks.example.com:8443",
            "localhost",
            "10.0.0.1",
            "[::1]",
            "user@hooks.example.com",
            "-a.example.com",
            "",
            "a..b.com",
        ] {
            assert_eq!(normalize_webhook_host(bad), None, "{bad}");
        }
    }

    #[test]
    fn registration_validation() {
        registration().validate().unwrap();
        let mut r = registration();
        r.verified_custom_domain_host = Some("other.example.com".into());
        assert_eq!(r.validate(), Err(PublicWebhookError::Host));
        let mut r = registration();
        r.max_body_bytes = PUBLIC_WEBHOOK_MAX_BODY_BYTES + 1;
        assert_eq!(r.validate(), Err(PublicWebhookError::BodyCap));
        let mut r = registration();
        r.hub_epoch = 0;
        assert_eq!(r.validate(), Err(PublicWebhookError::Epoch));
        let mut r = registration();
        r.opaque_token = "whpub_short".into();
        assert_eq!(r.validate(), Err(PublicWebhookError::Token));
    }

    #[test]
    fn store_deadline_bounds() {
        assert_eq!(validate_store_deadline_ms(5_000), Ok(5_000));
        assert!(validate_store_deadline_ms(1_999).is_err());
        assert!(validate_store_deadline_ms(10_001).is_err());
    }

    #[test]
    fn edge_ack_statuses_separate_503_from_504() {
        assert_eq!(WebhookEdgeAck::Stored.http_status(), 200);
        assert_eq!(WebhookEdgeAck::Duplicate.http_status(), 409);
        assert_eq!(WebhookEdgeAck::HubOffline.http_status(), 503);
        assert_eq!(WebhookEdgeAck::HubStoreTimeout.http_status(), 504);
        assert_eq!(WebhookEdgeAck::Rejected(401).http_status(), 401);
        assert!(WebhookEdgeAck::HubStoreTimeout.retryable());
        assert!(WebhookEdgeAck::Rejected(503).retryable());
        assert!(!WebhookEdgeAck::Rejected(401).retryable());
        assert!(!WebhookEdgeAck::Stored.retryable());
    }

    #[test]
    fn shared_fixture_parses_and_round_trips() {
        let v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        let reg: PublicWebhookRegistration =
            serde_json::from_value(v["registration"].clone()).unwrap();
        reg.validate().unwrap();
        assert_eq!(serde_json::to_value(&reg).unwrap(), v["registration"]);
        let delivery: PublicWebhookDelivery =
            serde_json::from_value(v["delivery"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&delivery).unwrap(), v["delivery"]);
        let acks: Vec<WebhookEdgeAck> = serde_json::from_value(v["acks"].clone()).unwrap();
        assert_eq!(
            acks,
            vec![
                WebhookEdgeAck::Stored,
                WebhookEdgeAck::Duplicate,
                WebhookEdgeAck::Rejected(401),
                WebhookEdgeAck::HubOffline,
                WebhookEdgeAck::HubStoreTimeout,
            ]
        );
        assert_eq!(serde_json::to_value(&acks).unwrap(), v["acks"]);
    }

    #[test]
    fn signing_bytes_are_domain_separated() {
        let a = OldHubWebhookLeaseRevoked::signing_bytes(3, "node-a", 10);
        let b = WebhookBindUpdate::signing_bytes("node-a", 3, "node-a", 10);
        assert_ne!(a, b);
        assert!(a.starts_with(WEBHOOK_LEASE_REVOKED_TAG.as_bytes()));
    }

    #[test]
    fn sealed_secret_debug_hides_ciphertext() {
        let s = SealedWebhookSecret {
            recipient_node_id: "node-b".into(),
            ephemeral_public: "EPH".into(),
            nonce: "NONCE".into(),
            ciphertext: "CIPHERTEXT".into(),
        };
        let dbg = format!("{s:?}");
        assert!(!dbg.contains("CIPHERTEXT") && !dbg.contains("EPH"));
    }

    #[test]
    fn registration_and_delivery_debug_redact_credentials_and_payloads() {
        let mut r = registration();
        r.opaque_token = format!("whpub_{}", "Z".repeat(43));
        let dbg = format!("{r:?}");
        assert!(!dbg.contains("ZZZZZZZZ"), "{dbg}");
        let d = PublicWebhookDelivery {
            webhook_id: "wh".into(),
            hub_epoch: 1,
            url_secret: Some("URLSECRETSENTINEL".into()),
            headers: BTreeMap::from([("x-sig".to_owned(), "SIGSENTINEL".to_owned())]),
            path: "/v1/hooks/wh".into(),
            query: "token=QUERYSENTINEL".into(),
            body_b64: "Qk9EWVNFTlRJTkVM".into(),
            peer_ip: "203.0.113.9".into(),
            received_at_ms: 1,
        };
        let dbg = format!("{d:?}");
        for sentinel in [
            "URLSECRETSENTINEL",
            "SIGSENTINEL",
            "QUERYSENTINEL",
            "Qk9EWVNFTlRJTkVM",
        ] {
            assert!(!dbg.contains(sentinel), "{sentinel} leaked: {dbg}");
        }
        assert!(dbg.contains("x-sig"));
    }
}
