//! A thread's title regeneration: the pending request and the last one's outcome.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    pub enum TitleRegenerationOutcome {
        Renamed => "renamed",
        Unchanged => "unchanged",
        Failed => "failed",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TitleRegeneration {
    pub request_id: crate::RequestId,
    #[serde(
        deserialize_with = "regeneration_timestamp",
        serialize_with = "serialize_regeneration_timestamp"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub started_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LastTitleRegeneration {
    pub request_id: crate::RequestId,
    pub outcome: TitleRegenerationOutcome,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "regeneration_message",
        serialize_with = "serialize_regeneration_message"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(max = 200))]
    pub message: Option<String>,
    #[serde(
        deserialize_with = "regeneration_timestamp",
        serialize_with = "serialize_regeneration_timestamp"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub completed_at: String,
}

fn regeneration_timestamp<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if crate::serde_util::is_rfc3339(&value) {
        Ok(value)
    } else {
        Err(serde::de::Error::custom("invalid timestamp"))
    }
}

fn serialize_regeneration_timestamp<S: serde::Serializer>(
    value: &str,
    s: S,
) -> Result<S::Ok, S::Error> {
    if !crate::serde_util::is_rfc3339(value) {
        return Err(serde::ser::Error::custom("invalid timestamp"));
    }
    s.serialize_str(value)
}

fn regeneration_message<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if value.chars().count() > crate::limits::NEEDS_YOU_SUMMARY_MAX_CHARS {
        return Err(serde::de::Error::custom(
            "title regeneration message too long",
        ));
    }
    Ok(Some(value))
}

fn serialize_regeneration_message<S: serde::Serializer>(
    value: &Option<String>,
    s: S,
) -> Result<S::Ok, S::Error> {
    if value
        .as_ref()
        .is_some_and(|v| v.chars().count() > crate::limits::NEEDS_YOU_SUMMARY_MAX_CHARS)
    {
        return Err(serde::ser::Error::custom(
            "title regeneration message too long",
        ));
    }
    value.serialize(s)
}
