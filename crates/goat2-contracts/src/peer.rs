//! Placement frames for the Pen peer stream, never the UI socket.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Wire counterpart of `goat2_fleet::admission::PlacementKey`, field for field.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlacementKey {
    pub owner_key: String,
    /// Integers are bounded by the wire-safe JavaScript integer limit.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub attempt: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub issued_at_ms: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub fence: u64,
}

/// Maps to fleet `FencedRefusal` by variant name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlacementFencedRefusal {
    Full,
    Cordoned,
}

/// Maps to fleet `AdmitRefusal` by variant name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlacementAdmitRefusal {
    Expired,
    Future,
    PlacerBound,
}

/// Wire mapping from fleet `TargetAnswer`: Started, NotStarted, Conflicting and Pending map
/// field for field; Refused(refusal) maps to Refused { kind }, and StoreUnavailable(reason) to
/// StoreUnavailable { reason }. ResourceExhausted is a peer-stream limit, not a fleet answer.
/// Fleet's NoAnswer is placer-local and has no wire representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PlacementAnswer {
    Started {
        thread_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        run_id: Option<String>,
    },
    NotStarted {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String")]
        thread_id: Option<String>,
        reason: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "PlacementFencedRefusal")]
        refused: Option<PlacementFencedRefusal>,
    },
    Refused {
        kind: PlacementAdmitRefusal,
    },
    /// The control record or payload digest differs from the request.
    Conflicting {},
    /// The target's control view cannot yet see the attempt.
    Pending {},
    StoreUnavailable {
        reason: String,
    },
    /// The peer stream's in-flight bound has been reached.
    ResourceExhausted {},
}

/// Peer-only frames. The sender is taken from the authenticated Pen session, never this frame.
/// Target rows are keyed by `(lineageId, key)`. The placer deadline is 30 seconds; the target
/// waits about 20 seconds to join before answering Pending. Deadline or stream loss becomes
/// placer-local NoAnswer, never a refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PeerFrame {
    PlacementStart {
        #[serde(deserialize_with = "crate::subscribe::client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        /// The control record's lineage identifier.
        lineage_id: String,
        key: PlacementKey,
        /// The control record's payload_json, carried byte for byte as a JSON string.
        /// Serde enforces the byte bound; JSON Schema maxLength counts Unicode code points.
        #[serde(with = "payload")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(max = 8388608))]
        payload_json: String,
    },
    PlacementAnswer {
        #[serde(deserialize_with = "crate::subscribe::client_frame_id")]
        #[schemars(length(min = 1, max = 256))]
        req_id: String,
        answer: PlacementAnswer,
    },
}

mod payload {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let value = String::deserialize(d)?;
        if value.len() > crate::limits::WS_MAX_CLIENT_MESSAGE_BYTES {
            return Err(serde::de::Error::custom("placement payload too large"));
        }
        Ok(value)
    }

    pub fn serialize<S: Serializer>(value: &str, s: S) -> Result<S::Ok, S::Error> {
        if value.len() > crate::limits::WS_MAX_CLIENT_MESSAGE_BYTES {
            return Err(serde::ser::Error::custom("placement payload too large"));
        }
        s.serialize_str(value)
    }
}
