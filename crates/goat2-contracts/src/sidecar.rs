//! Wire contracts for pluggable external bot sidecar slots (HTTP+SSE).
//!
//! All types in this module are additive and never carry bearer credentials.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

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
}
