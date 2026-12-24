//! Wire contracts for read-only guest share links and authenticated inbound webhook ingress.
//!
//! Every struct here carries wire-safe metadata only: raw share tokens, signing keys, and
//! webhook secrets are never serialized in these contract records.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ThreadId;

/// Access scope granted by a guest share link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuestShareScope {
    ThreadSnapshot,
    ThreadReadOnly,
}

/// Lifecycle state of a guest share link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuestShareStatus {
    Active,
    Revoked,
    Expired,
}

/// Wire-safe metadata describing an issued guest share link (never carries raw tokens or keys).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GuestShareRecord {
    pub share_id: String,
    pub thread_id: ThreadId,
    pub scope: GuestShareScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[schemars(with = "Option<u64>")]
    #[ts(as = "Option<u64>")]
    pub snapshot_seq: Option<u64>,
    pub status: GuestShareStatus,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub created_at_ms: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[schemars(with = "Option<u64>")]
    #[ts(as = "Option<u64>")]
    pub revoked_at_ms: Option<u64>,
    pub redacted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
}

/// Request payload to mint a signed, time-bounded, read-only guest share link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuestShareCreateInput {
    pub thread_id: ThreadId,
    pub scope: GuestShareScope,
    pub ttl_seconds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[schemars(with = "Option<u64>")]
    #[ts(as = "Option<u64>")]
    pub snapshot_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
}

/// Single redacted message projected into a read-only guest share view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GuestShareMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub seq: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub created_at_ms: u64,
}

/// Redacted, read-only thread view rendered for a verified guest share token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GuestShareSnapshotView {
    pub share_id: String,
    pub thread_id: ThreadId,
    pub scope: GuestShareScope,
    pub title: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub created_at_ms: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[schemars(with = "Option<u64>")]
    #[ts(as = "Option<u64>")]
    pub snapshot_seq: Option<u64>,
    pub redacted: bool,
    pub read_only: bool,
    pub items: Vec<GuestShareMessage>,
}

/// Digest encoding used in an inbound webhook signature header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WebhookSignatureEncoding {
    Hex,
    Base64,
}

/// Fail-closed verification outcome for an inbound webhook delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WebhookIngressVerdict {
    Accepted,
    RejectedHold,
    RejectedRateLimited,
    RejectedPayloadTooLarge,
    RejectedTimestampOutOfWindow,
    RejectedMissingSignature,
    RejectedInvalidSignature,
    RejectedReplay,
}

/// Wire-safe configuration for an inbound webhook endpoint (never carries signing secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebhookIngressConfig {
    pub webhook_id: String,
    pub signature_header: String,
    pub timestamp_header: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signature_prefix: Option<String>,
    pub encoding: WebhookSignatureEncoding,
    pub replay_window_secs: u32,
    pub max_payload_bytes: u32,
    pub rate_limit_per_minute: u32,
    pub held: bool,
    /// Senders must also put a secret in the address (/v1/hooks/{id}/{secret}). The secret itself is never here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub url_secret_required: bool,
}

/// Decision returned by the webhook ingress verifier for one inbound delivery attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebhookIngressDecision {
    pub verdict: WebhookIngressVerdict,
    pub webhook_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery_id: Option<String>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub verified_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retry_after_secs: Option<u32>,
    pub reason: String,
}
