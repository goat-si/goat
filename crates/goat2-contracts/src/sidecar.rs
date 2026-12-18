//! Wire contracts for pluggable external bot sidecar slots (HTTP+SSE).
//!
//! All types in this module are additive and never carry bearer credentials.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::BotId;
use crate::model::RuntimeMode;
use crate::secret::SecretPlaintext;

/// Thread ID prefix for sidecar slot conversations. Every sender on a sidecar slot is an unlinked
/// external sender, so one such thread never proves an identity.
pub const SIDECAR_CONVERSATION_THREAD_PREFIX: &str = "thr_sidecar_";

/// Lifecycle and connectivity state of a pluggable external bot sidecar slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidecarSlotState {
    Stopped,
    Starting,
    Healthy,
    Degraded,
    Disconnected,
    Stopping,
    Failed,
}

/// Policy applied when a sidecar slot's bounded inbound event queue is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidecarBackpressurePolicy {
    DropNewest,
    BlockWithTimeout,
}

/// Delivery state of one outbound reply the host sent to a sidecar slot.
///
/// `SidecarAccepted` only means the sidecar answered HTTP 2xx; the reply counts as delivered
/// upstream only after the sidecar sends a `delivery.confirmed` event (`UpstreamConfirmed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidecarDeliveryReceiptState {
    PendingSend,
    SidecarAccepted,
    UpstreamConfirmed,
    Failed,
}

/// Why an outbound sidecar reply ended in [`SidecarDeliveryReceiptState::Failed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidecarDeliveryFailureReason {
    /// The sidecar answered HTTP 401 or 403. The host does not retry and marks the slot unhealthy.
    Unauthorized,
    /// The sidecar answered with a non-retryable HTTP status, or the slot was removed.
    Rejected,
}

/// The latest outbound reply receipt of a sidecar slot. Carries only allowlisted scalars from the
/// sidecar's acknowledgement, never its raw response body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarDeliveryReceipt {
    pub request_id: String,
    pub state: SidecarDeliveryReceiptState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure_reason: Option<SidecarDeliveryFailureReason>,
    /// HTTP status of the last send attempt, when one completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status_code: Option<u16>,
    /// The sidecar's own message id (at most 128 ASCII characters), when it sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_message_id: Option<String>,
    #[serde(with = "crate::serde_util::safe_i64")]
    #[ts(as = "i64")]
    #[schemars(with = "i64")]
    pub updated_at_ms: i64,
}

/// Saved, non-secret settings of one sidecar slot. The bearer token is write-only: only
/// `has_bearer_token` is ever returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSlotSettings {
    pub slot_id: String,
    pub display_name: String,
    /// Loopback-only origin (`http://127.0.0.1`, `http://[::1]` or `http://localhost`).
    pub base_url: String,
    pub enabled: bool,
    /// The bot that answers this slot; the main bot when absent. Set by the owner, never by the sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_bot_id: Option<BotId>,
    /// Runtime mode ceiling for turns this slot opens. Defaults to `approval-required`.
    #[serde(default = "crate::slack::default_unlinked_runtime_mode_ceiling")]
    pub effective_runtime_mode: RuntimeMode,
    /// Sender ids allowed to open bot turns. Empty rejects every sender unless `open_dm` is on.
    #[serde(default)]
    pub allowed_sender_ids: Vec<String>,
    /// Accept every sender when `allowed_sender_ids` is empty. Off by default.
    #[serde(default)]
    pub open_dm: bool,
    /// Pass inbound attachment metadata through. Off by default.
    #[serde(default)]
    pub allow_attachments: bool,
    pub backpressure_policy: SidecarBackpressurePolicy,
    #[serde(default)]
    pub has_bearer_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub events_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub health_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outbound_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shutdown_path: Option<String>,
}

/// One sidecar slot as Settings shows it: saved settings, live status when the slot runs, and the
/// latest outbound reply receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSlotView {
    pub settings: SidecarSlotSettings,
    /// Live status; absent while the slot is disabled or not running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<SidecarSlotSummary>,
    /// Inbound events received but not yet admitted (replayed on the next start).
    #[serde(default, with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub pending_inbound: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_receipt: Option<SidecarDeliveryReceipt>,
    /// What the owner should act on since the slot last started, for example a refused bearer
    /// token. Host text; credentials are redacted before it is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub owner_alert: Option<String>,
}

/// Create-or-update input for one sidecar slot. Omitted optional fields keep their saved value
/// (or the default for a new slot). `bearer_token` is write-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSlotInput {
    pub slot_id: String,
    pub display_name: String,
    pub base_url: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effective_runtime_mode: Option<RuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allowed_sender_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub open_dm: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allow_attachments: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub backpressure_policy: Option<SidecarBackpressurePolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub events_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub health_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outbound_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shutdown_path: Option<String>,
    /// New bearer token; required for a new slot, kept when omitted on an update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bearer_token: Option<SecretPlaintext>,
}

/// Status and health summary for one registered external bot sidecar slot.
///
/// `base_url` is always a sanitized loopback origin with no embedded credentials,
/// and `last_error` is always redacted before being stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSlotSummary {
    pub id: String,
    pub display_name: String,
    pub base_url: String,
    pub state: SidecarSlotState,
    pub healthy: bool,
    pub backpressure_policy: SidecarBackpressurePolicy,
    pub consecutive_failures: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub reconnect_count: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub events_received: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub events_dropped: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_event_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "safe_i64_opt"
    )]
    #[ts(optional, as = "Option<i64>")]
    #[schemars(with = "Option<i64>")]
    pub last_heartbeat_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
}

/// Inbound event envelope delivered from an external bot sidecar SSE stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarEventEnvelope {
    pub slot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub event_id: Option<String>,
    pub event_type: String,
    pub payload: serde_json::Value,
    #[serde(with = "crate::serde_util::safe_i64")]
    #[ts(as = "i64")]
    #[schemars(with = "i64")]
    pub received_at_ms: i64,
}

/// Outbound JSON message dispatched to an external bot sidecar slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarOutboundMessage {
    pub request_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub metadata: Option<serde_json::Value>,
}

/// Health payload returned by an external bot sidecar's `/health` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SidecarHealthPayload {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub uptime_secs: Option<u64>,
}

mod safe_i64_opt {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<i64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) => crate::serde_util::safe_i64::serialize(v, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<i64>, D::Error> {
        #[derive(Deserialize)]
        struct Wrap(#[serde(with = "crate::serde_util::safe_i64")] i64);
        Ok(Option::<Wrap>::deserialize(deserializer)?.map(|Wrap(v)| v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sidecar_contracts_round_trip_camel_case() {
        let summary = SidecarSlotSummary {
            id: "relay-1".into(),
            display_name: "External Bot Relay".into(),
            base_url: "http://127.0.0.1:4100".into(),
            state: SidecarSlotState::Healthy,
            healthy: true,
            backpressure_policy: SidecarBackpressurePolicy::DropNewest,
            consecutive_failures: 0,
            reconnect_count: 2,
            events_received: 15,
            events_dropped: 1,
            last_event_id: Some("evt-15".into()),
            last_heartbeat_ms: Some(1_735_000_000_000),
            last_error: None,
        };
        let encoded = serde_json::to_value(&summary).unwrap();
        assert_eq!(encoded["state"], json!("healthy"));
        assert_eq!(encoded["backpressurePolicy"], json!("drop_newest"));
        assert_eq!(encoded["baseUrl"], json!("http://127.0.0.1:4100"));
        assert!(encoded.get("lastError").is_none());
        let decoded: SidecarSlotSummary = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, summary);

        let event = SidecarEventEnvelope {
            slot_id: "relay-1".into(),
            event_id: Some("evt-15".into()),
            event_type: "message".into(),
            payload: json!({"text": "hello"}),
            received_at_ms: 1_735_000_000_123,
        };
        let encoded_evt = serde_json::to_value(&event).unwrap();
        assert_eq!(encoded_evt["slotId"], json!("relay-1"));
        assert_eq!(
            serde_json::from_value::<SidecarEventEnvelope>(encoded_evt).unwrap(),
            event
        );

        let outbound = SidecarOutboundMessage {
            request_id: "req-1".into(),
            kind: "reply".into(),
            thread_id: Some("thread-7".into()),
            text: Some("pong".into()),
            metadata: Some(json!({"priority": "normal"})),
        };
        let encoded_out = serde_json::to_value(&outbound).unwrap();
        assert_eq!(encoded_out["requestId"], json!("req-1"));
        assert_eq!(
            serde_json::from_value::<SidecarOutboundMessage>(encoded_out).unwrap(),
            outbound
        );

        let health = SidecarHealthPayload {
            status: "ok".into(),
            version: Some("1.0.0".into()),
            uptime_secs: Some(42),
        };
        let encoded_health = serde_json::to_value(&health).unwrap();
        assert_eq!(encoded_health["uptimeSecs"], json!(42));
        assert_eq!(
            serde_json::from_value::<SidecarHealthPayload>(encoded_health).unwrap(),
            health
        );
    }

    #[test]
    fn sidecar_slot_input_debug_redacts_bearer_token() {
        let canary = "sidecar-bearer-canary-7f3a";
        let input = SidecarSlotInput {
            slot_id: "relay-1".into(),
            display_name: "Relay".into(),
            base_url: "http://127.0.0.1:4100".into(),
            enabled: true,
            target_bot_id: None,
            effective_runtime_mode: None,
            allowed_sender_ids: None,
            open_dm: None,
            allow_attachments: None,
            backpressure_policy: None,
            events_path: None,
            health_path: None,
            outbound_path: None,
            shutdown_path: None,
            bearer_token: Some(SecretPlaintext::new(canary)),
        };
        let debug = format!("{input:?} {input:#?}");
        assert!(!debug.contains(canary), "{debug}");
        assert!(debug.contains("SecretPlaintext(<redacted>)"), "{debug}");
    }

    #[test]
    fn sidecar_slot_settings_deserialize_fail_closed_defaults() {
        let settings: SidecarSlotSettings = serde_json::from_value(json!({
            "slotId": "relay-1",
            "displayName": "Relay",
            "baseUrl": "http://127.0.0.1:4100",
            "enabled": true,
            "backpressurePolicy": "drop_newest"
        }))
        .unwrap();
        assert_eq!(
            settings.effective_runtime_mode,
            RuntimeMode::ApprovalRequired
        );
        assert!(!settings.open_dm);
        assert!(!settings.allow_attachments);
    }
}
