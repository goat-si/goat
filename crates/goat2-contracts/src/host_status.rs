//! Live host pressure and admission; never persisted to thread logs or cards.
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

use crate::{ProviderInstanceId, ThreadId};

crate::open_enum! { pub enum HostPressureLevel { Ok => "ok", Elevated => "elevated", Critical => "critical", } }
crate::open_enum! { pub enum HostPressureSignal { Load => "load", Cpu => "cpu", Memory => "memory", Disk => "disk", Thermal => "thermal", EventLoop => "event_loop", } }
crate::open_enum! { pub enum HostPressureReasonLevel { Elevated => "elevated", Critical => "critical", } }
// "unknown" on the wire: the host could not tell (no route it knows how to check, or the check itself failed).
crate::open_enum! { pub enum ProviderRouteState { Ok => "ok", Unreachable => "unreachable", Undetermined => "unknown", } }

/// Whether a provider instance on this host reaches the model endpoint it routes through (P1 backlog 2026-12-03:
/// a worker's local model proxy did not come back after a reboot while its provider still looked ready, because the
/// provider probe checks the CLI and sign-in, never the route). Live, never persisted. `reason` says why a route is
/// unreachable or unknown, one line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRouteHealth {
    pub provider_instance_id: ProviderInstanceId,
    pub state: ProviderRouteState,
    #[serde(deserialize_with = "timestamp", serialize_with = "serialize_timestamp")]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub checked_at: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_message",
        serialize_with = "serialize_optional_message"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 500),
        regex(pattern = r"^[^\r\n\u0085\u2028\u2029]*\S[^\r\n\u0085\u2028\u2029]*$")
    )]
    pub reason: Option<String>,
}

/// At most this many provider routes in one host status (one per provider instance).
pub const MAX_PROVIDER_ROUTES: usize = 64;

/// The client-host frame contract level this host serves, sent as `host_status.contractsVersion` (P15-10). A client
/// feature whose manifest needs a higher level (`requires.contractsMin`, apps/web feature slots) shows "host too old"
/// instead of running against frames this host does not serve. A host before the field omits it, which clients read as
/// 0. Raise it when a client feature needs host behavior that no host_status capability flag names.
pub const HOST_CONTRACTS_VERSION: u32 = 1;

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
    /// Present and true when admission is held by hard pressure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub hard_hold: Option<bool>,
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
fn optional_message<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    message(d).map(Some)
}
/// `providerRoutes` on host_status: at most [`MAX_PROVIDER_ROUTES`], one per provider instance.
pub(crate) fn provider_routes<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Vec<ProviderRouteHealth>, D::Error> {
    let value = Vec::<ProviderRouteHealth>::deserialize(d)?;
    if value.is_empty() {
        return Err(de::Error::custom("providerRoutes is omitted when empty"));
    }
    if value.len() > MAX_PROVIDER_ROUTES {
        return Err(de::Error::custom("too many provider routes"));
    }
    let mut seen = std::collections::HashSet::new();
    if !value
        .iter()
        .all(|r| seen.insert(r.provider_instance_id.clone()))
    {
        return Err(de::Error::custom("duplicate provider route"));
    }
    Ok(value)
}
pub(crate) fn serialize_provider_routes<S: Serializer>(
    value: &[ProviderRouteHealth],
    s: S,
) -> Result<S::Ok, S::Error> {
    if value.len() > MAX_PROVIDER_ROUTES {
        return Err(ser::Error::custom("too many provider routes"));
    }
    let mut seen = std::collections::HashSet::new();
    if !value.iter().all(|r| seen.insert(&r.provider_instance_id)) {
        return Err(ser::Error::custom("duplicate provider route"));
    }
    value.serialize(s)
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
fn serialize_optional_message<S: Serializer>(
    value: &Option<String>,
    s: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => serialize_message(value, s),
        None => s.serialize_none(),
    }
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
