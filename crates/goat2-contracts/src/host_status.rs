//! Live host pressure and admission; never persisted to thread logs or cards.
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

use crate::ThreadId;

crate::open_enum! { pub enum HostPressureLevel { Ok => "ok", Elevated => "elevated", Critical => "critical", } }
crate::open_enum! { pub enum HostPressureSignal { Load => "load", Cpu => "cpu", Memory => "memory", Disk => "disk", EventLoop => "event_loop", } }
crate::open_enum! { pub enum HostPressureReasonLevel { Elevated => "elevated", Critical => "critical", } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostPressureReason {
    pub signal: HostPressureSignal,
    pub level: HostPressureReasonLevel,
    #[serde(deserialize_with = "message", serialize_with = "serialize_message")]
    #[schemars(
        length(min = 1, max = 500),
        regex(pattern = r"^[^\r\n\u0085\u2028\u2029]*\S[^\r\n\u0085\u2028\u2029]*$")
    )]
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostPressure {
    pub level: HostPressureLevel,
    #[serde(deserialize_with = "timestamp", serialize_with = "serialize_timestamp")]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub since: String,
    #[serde(deserialize_with = "reasons", serialize_with = "serialize_reasons")]
    #[schemars(length(max = 16))]
    pub reasons: Vec<HostPressureReason>,
    #[serde(
        deserialize_with = "load_per_core",
        serialize_with = "serialize_load_per_core"
    )]
    #[schemars(with = "crate::serde_util::Nullable<f64>", range(min = 0.0))]
    pub load_per_core: Option<f64>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u32>")]
    pub event_loop_delay_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostDiskPressure {
    pub level: HostPressureLevel,
    #[serde(deserialize_with = "timestamp", serialize_with = "serialize_timestamp")]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub since: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub available_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub total_bytes: u64,
}

/// A folder on this host whose disk checks did not answer in time (the host's bounded folder
/// probes, P0 2026-12-05): requests for it answer `workspace_not_responding` at once until it
/// answers again. On macOS the usual cause is a privacy (TCC) prompt nobody answered, for example
/// after an update moved the host binary and its Full Disk Access grant no longer applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostFolderNotResponding {
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    /// When its stuck check started (or the last one timed out).
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub since: String,
    /// The host runs on macOS: the likely cause is a privacy prompt waiting for approval.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub likely_macos_permission: bool,
    /// What the person can do, written by the host for every client alike.
    #[schemars(length(min = 1, max = 1000))]
    pub hint: String,
}

/// waitingThreadIds lists threads whose next run is held by pressure, oldest first, capped at 1000.
/// Waiting is the true count, so waitingThreadIds may be truncated.
/// maxRuns is null without a fixed cap, and is set only by GOAT2_MAX_RUNS or tests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostAdmission {
    pub running: u32,
    pub waiting: u32,
    #[serde(
        deserialize_with = "waiting_ids",
        serialize_with = "serialize_waiting_ids"
    )]
    #[schemars(length(max = 1000))]
    pub waiting_thread_ids: Vec<ThreadId>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u32>")]
    pub max_runs: Option<u32>,
}

fn message<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    let trimmed = value.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    if trimmed.is_empty()
        || trimmed.contains(['\r', '\n', '\u{0085}', '\u{2028}', '\u{2029}'])
        || trimmed.encode_utf16().count() > 500
    {
        return Err(de::Error::custom("invalid pressure reason"));
    }
    Ok(trimmed.to_owned())
}
fn timestamp<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if !crate::serde_util::is_rfc3339(&value) {
        return Err(de::Error::custom("invalid timestamp"));
    }
    Ok(value)
}
fn reasons<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<HostPressureReason>, D::Error> {
    let value = Vec::<HostPressureReason>::deserialize(d)?;
    if value.len() > 16 {
        return Err(de::Error::custom("too many pressure reasons"));
    }
    Ok(value)
}
fn waiting_ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ThreadId>, D::Error> {
    let value = Vec::<ThreadId>::deserialize(d)?;
    if value.len() > 1000 {
        return Err(de::Error::custom("too many waiting thread ids"));
    }
    Ok(value)
}
fn load_per_core<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    let value = Option::<f64>::deserialize(d)?;
    if value.is_some_and(|v| !v.is_finite() || v < 0.0) {
        return Err(de::Error::custom("invalid load per core"));
    }
    Ok(value)
}

fn serialize_message<S: Serializer>(value: &str, s: S) -> Result<S::Ok, S::Error> {
    let value = value.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    if value.is_empty()
        || value.contains(['\r', '\n', '\u{0085}', '\u{2028}', '\u{2029}'])
        || value.encode_utf16().count() > 500
    {
        return Err(ser::Error::custom("invalid pressure reason"));
    }
    s.serialize_str(value)
}
fn serialize_timestamp<S: Serializer>(value: &str, s: S) -> Result<S::Ok, S::Error> {
    if !crate::serde_util::is_rfc3339(value) {
        return Err(ser::Error::custom("invalid timestamp"));
    }
    s.serialize_str(value)
}
fn serialize_reasons<S: Serializer>(value: &[HostPressureReason], s: S) -> Result<S::Ok, S::Error> {
    if value.len() > 16 {
        return Err(ser::Error::custom("too many pressure reasons"));
    }
    value.serialize(s)
}
fn serialize_waiting_ids<S: Serializer>(value: &[ThreadId], s: S) -> Result<S::Ok, S::Error> {
    if value.len() > 1000 {
        return Err(ser::Error::custom("too many waiting thread ids"));
    }
    value.serialize(s)
}
fn serialize_load_per_core<S: Serializer>(value: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    if value.is_some_and(|v| !v.is_finite() || v < 0.0) {
        return Err(ser::Error::custom("invalid load per core"));
    }
    value.serialize(s)
}
