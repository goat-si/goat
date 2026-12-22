use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::public_webhook::{
    OldHubWebhookLeaseRevoked, PUBLIC_WEBHOOK_MAX_BODY_BYTES, PUBLIC_WEBHOOK_MAX_ID_BYTES,
    SealedWebhookSecret,
};
use goat2_contracts::{WebhookIngressConfig, WebhookSignatureEncoding};
use goat2_host_core::gateway::store::{
    MAX_PENDING_WEBHOOK_BYTES, MAX_PENDING_WEBHOOKS, PendingWebhook,
};
use goat2_host_core::gateway::transfer::SealedPublicRoute;
use goat2_host_core::gateway::webhooks::{
    MAX_PAYLOAD_BYTES_CAP, MAX_RATE_LIMIT_PER_MINUTE, MAX_REPLAY_ENTRIES, MAX_REPLAY_WINDOW_SECS,
    MIN_REPLAY_WINDOW_SECS, WebhookAuthScheme,
};
use goat2_host_ports::scheduled_tasks::webhook_transfer::WebhookTaskSnapshot;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{TransferError, validate_transfer_id};

pub const MAX_PORTABLE_WEBHOOK_BUNDLE_BYTES: usize = 96 * 1024 * 1024;
const MAX_REPLAY_KEY_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookSchemeTransfer {
    Standard,
    GitHub,
    Slack,
    BodyHmac,
    StandardWebhooks,
    BearerOrPathSecret,
}

impl From<WebhookAuthScheme> for WebhookSchemeTransfer {
    fn from(value: WebhookAuthScheme) -> Self {
        match value {
            WebhookAuthScheme::Standard => Self::Standard,
            WebhookAuthScheme::GitHub => Self::GitHub,
            WebhookAuthScheme::Slack => Self::Slack,
            WebhookAuthScheme::BodyHmac => Self::BodyHmac,
            WebhookAuthScheme::StandardWebhooks => Self::StandardWebhooks,
            WebhookAuthScheme::BearerOrPathSecret => Self::BearerOrPathSecret,
        }
    }
}

impl From<WebhookSchemeTransfer> for WebhookAuthScheme {
    fn from(value: WebhookSchemeTransfer) -> Self {
        match value {
            WebhookSchemeTransfer::Standard => Self::Standard,
            WebhookSchemeTransfer::GitHub => Self::GitHub,
            WebhookSchemeTransfer::Slack => Self::Slack,
            WebhookSchemeTransfer::BodyHmac => Self::BodyHmac,
            WebhookSchemeTransfer::StandardWebhooks => Self::StandardWebhooks,
            WebhookSchemeTransfer::BearerOrPathSecret => Self::BearerOrPathSecret,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ActivationProof {
    LeaseRevoked(OldHubWebhookLeaseRevoked),
    ExpiredEpochFence { hub_epoch: u64 },
}

/// Six parts: sealed endpoint config/secret, task record, admissions, deliveries, outbox and replay nonces.
/// `Debug` uses the redacted implementations of the sealed secret, task and pending delivery types.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PortableWebhookBundle {
    pub version: u32,
    pub transfer_id: String,
    pub old_hub_node_id: String,
    pub target_hub_node_id: String,
    pub old_hub_epoch: u64,
    pub task: WebhookTaskSnapshot,
    pub config: WebhookIngressConfig,
    pub scheme: WebhookSchemeTransfer,
    pub timestamp_in_signed_payload: bool,
    pub sealed_secret: SealedWebhookSecret,
    /// The routine's URL token, sealed to the target like the secret. The task part never carries it
    /// (`task.webhook_token` is always `None` in a bundle); the target restores it at import.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed_url_token: Option<SealedWebhookSecret>,
    /// The endpoint's declared URL secret, sealed the same way. Present exactly when config.urlSecretRequired is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed_url_secret: Option<SealedWebhookSecret>,
    /// The webhook's public address on a relay, its token sealed the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_route: Option<SealedPublicRoute>,
    pub replay_nonces: Vec<(String, u64)>,
    #[serde(with = "outbox_wire")]
    pub outbox: Vec<PendingWebhook>,
    pub proof: ActivationProof,
}

impl PortableWebhookBundle {
    pub fn to_json(&self) -> Result<Vec<u8>, TransferError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| TransferError::InvalidBundle)?;
        if bytes.len() > MAX_PORTABLE_WEBHOOK_BUNDLE_BYTES {
            return Err(TransferError::InvalidBundle);
        }
        Ok(bytes)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, TransferError> {
        if bytes.len() > MAX_PORTABLE_WEBHOOK_BUNDLE_BYTES {
            return Err(TransferError::InvalidBundle);
        }
        let bundle: Self =
            serde_json::from_slice(bytes).map_err(|_| TransferError::InvalidBundle)?;
        bundle.validate()?;
        Ok(bundle)
    }

    pub fn validate(&self) -> Result<(), TransferError> {
        validate_transfer_id(&self.transfer_id)?;
        self.task
            .validate()
            .map_err(|_| TransferError::InvalidBundle)?;
        if self.version != 1
            || self.old_hub_epoch == 0
            || self.old_hub_epoch == u64::MAX
            || self.old_hub_node_id == self.target_hub_node_id
            || self.task.task.id != self.config.webhook_id
            || self.sealed_secret.recipient_node_id != self.target_hub_node_id
            || self.task.task.webhook_token.is_some()
            || self.config.url_secret_required != self.sealed_url_secret.is_some()
            || self
                .sealed_url_secret
                .as_ref()
                .is_some_and(|sealed| sealed.recipient_node_id != self.target_hub_node_id)
            || self
                .public_route
                .as_ref()
                .is_some_and(|r| r.sealed_token.recipient_node_id != self.target_hub_node_id)
            || self
                .sealed_url_token
                .as_ref()
                .is_some_and(|sealed| sealed.recipient_node_id != self.target_hub_node_id)
            || self.task.task.gate_script.is_some()
            || !valid_id(&self.old_hub_node_id)
            || !valid_id(&self.target_hub_node_id)
            || self.config.signature_header.is_empty()
            || self.config.signature_header.len() > 256
            || self.config.timestamp_header.len() > 256
            || self
                .config
                .signature_prefix
                .as_ref()
                .is_some_and(|p| p.len() > 64)
            || !(MIN_REPLAY_WINDOW_SECS..=MAX_REPLAY_WINDOW_SECS)
                .contains(&self.config.replay_window_secs)
            || !(1..=MAX_PAYLOAD_BYTES_CAP).contains(&self.config.max_payload_bytes)
            || !(1..=MAX_RATE_LIMIT_PER_MINUTE).contains(&self.config.rate_limit_per_minute)
        {
            return Err(TransferError::InvalidBundle);
        }
        match self.scheme {
            WebhookSchemeTransfer::GitHub
                if self.config.signature_header != "X-Hub-Signature-256"
                    || self.config.signature_prefix.as_deref() != Some("sha256=")
                    || self.config.encoding != WebhookSignatureEncoding::Hex =>
            {
                return Err(TransferError::InvalidBundle);
            }
            WebhookSchemeTransfer::Slack
                if self.config.signature_header != "X-Slack-Signature"
                    || self.config.signature_prefix.as_deref() != Some("v0=")
                    || self.config.encoding != WebhookSignatureEncoding::Hex
                    || !self.timestamp_in_signed_payload =>
            {
                return Err(TransferError::InvalidBundle);
            }
            _ => {}
        }
        match &self.proof {
            ActivationProof::LeaseRevoked(proof)
                if proof.hub_epoch != self.old_hub_epoch
                    || proof.node_id != self.old_hub_node_id =>
            {
                return Err(TransferError::InvalidProof);
            }
            ActivationProof::ExpiredEpochFence { hub_epoch }
                if *hub_epoch != self.old_hub_epoch =>
            {
                return Err(TransferError::InvalidProof);
            }
            _ => {}
        }
        let mut replay_keys = BTreeSet::new();
        if self.replay_nonces.len() > MAX_REPLAY_ENTRIES
            || self.replay_nonces.iter().any(|(key, expiry)| {
                key.is_empty()
                    || key.len() > MAX_REPLAY_KEY_BYTES
                    || *expiry > i64::MAX as u64
                    || !replay_keys.insert(key.as_str())
            })
        {
            return Err(TransferError::InvalidBundle);
        }
        if self.outbox.len() > MAX_PENDING_WEBHOOKS as usize {
            return Err(TransferError::InvalidBundle);
        }
        let mut bytes = 0usize;
        let mut delivery_ids = BTreeSet::new();
        for row in &self.outbox {
            bytes = bytes.saturating_add(row.body.len());
            if row.webhook_id != self.config.webhook_id
                || row.delivery_id.is_empty()
                || row.delivery_id.len() > 128
                || !row.delivery_id.bytes().all(|b| (0x20..=0x7e).contains(&b))
                || !delivery_ids.insert(row.delivery_id.as_str())
                || row.body.len() > PUBLIC_WEBHOOK_MAX_BODY_BYTES as usize
                || row.received_at_ms > i64::MAX as u64
                || row.path.len() > 8192
                || row.query.len() > 8192
                || row.headers.len() > 256
            {
                return Err(TransferError::InvalidBundle);
            }
        }
        if bytes > MAX_PENDING_WEBHOOK_BYTES as usize {
            return Err(TransferError::InvalidBundle);
        }
        Ok(())
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= PUBLIC_WEBHOOK_MAX_ID_BYTES
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PendingWebhookWire {
    delivery_id: String,
    webhook_id: String,
    body_b64: String,
    headers: BTreeMap<String, String>,
    path: String,
    query: String,
    received_at_ms: u64,
}

mod outbox_wire {
    use super::*;

    pub fn serialize<S: Serializer>(
        rows: &[PendingWebhook],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        rows.iter()
            .map(|row| PendingWebhookWire {
                delivery_id: row.delivery_id.clone(),
                webhook_id: row.webhook_id.clone(),
                body_b64: URL_SAFE_NO_PAD.encode(&row.body),
                headers: row.headers.clone(),
                path: row.path.clone(),
                query: row.query.clone(),
                received_at_ms: row.received_at_ms,
            })
            .collect::<Vec<_>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<PendingWebhook>, D::Error> {
        Vec::<PendingWebhookWire>::deserialize(deserializer)?
            .into_iter()
            .map(|row| {
                Ok(PendingWebhook {
                    delivery_id: row.delivery_id,
                    webhook_id: row.webhook_id,
                    body: URL_SAFE_NO_PAD
                        .decode(&row.body_b64)
                        .map_err(serde::de::Error::custom)?,
                    headers: row.headers,
                    path: row.path,
                    query: row.query,
                    received_at_ms: row.received_at_ms,
                })
            })
            .collect()
    }
}
