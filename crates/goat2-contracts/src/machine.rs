//! Part 4 machine, fleet and mesh contracts. HostJsonFile is disk-only.
//! Records received from other machines ignore unknown fields for version compatibility;
//! client-to-host command inputs remain closed. MeshCache preserves unknown disk fields.
use crate::{HostAdmission, HostDiskPressure, HostFolderNotResponding, HostPressure};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

/// Disk-only mesh cache. A forwarding host can show these last-known cards before reconnecting;
/// it is never embedded in a frame. Unknown fields are retained when rewritten.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeshCache {
    #[serde(
        deserialize_with = "cache_machines_read",
        serialize_with = "cache_machines_write"
    )]
    #[schemars(length(max = 1000))]
    pub machines: Vec<MeshCacheEntry>,
    /// Which Pen node each remote device id arrived through (R-D; lane C review 2026-11-30): sorted by
    /// deviceId, each deviceId and each penNodeId at most once, at most 1000, absent when empty (null is invalid).
    ///
    /// Trust model, in plain words: a host links a remote machine over a Pen stream that Pen proved to come from
    /// one mesh node, and that machine names its own device id in its mesh_hello. The first node a device id
    /// arrives through keeps it (trust on first use): later, a node presenting a device id another node holds, or a
    /// device id other than the one it presented before, is refused (a fleet alert of kind identity says so). This
    /// stops one member from taking over a device id another node already holds; it does not prove a device id
    /// that has never linked. Every refusal is logged with both Pen node ids as well as alerted, and a machine's
    /// cards attach only after the check passes, under the bound device id. With 1000 bindings a new device id is
    /// refused (identity alert); no binding is ever evicted, since eviction would reopen takeover. The authority
    /// comes later with the signed membership of R-H / Part 10; the peer
    /// access check and this table are the two places it plugs in.
    ///
    /// A binding is identity memory, not access: it stays when its Pen node leaves the mesh membership (the machine's
    /// link, cards and alert go at once), so a snapshot that briefly lacks a member, or a member removed and added
    /// again, never reopens first use for its device id. A binding the host cannot write to this file is not made
    /// (the hello is refused without an alert and tried again later), and a file that does not parse is moved aside,
    /// never overwritten, so a restart never turns a binding back into first use.
    ///
    /// Recovery: a machine that keeps its device id under a new Pen node key (refused: its device id is held) is moved
    /// by trust_machine after the person confirms the holder row; if the old node has left the mesh the alert has no
    /// holder, and forget_machine on that device's own row frees it (after the 5-minute hold, during which only the
    /// old node may bind it). One that keeps its node key but gets a new device id (refused: the node named another
    /// one before) needs forget_machine on its old device row first. Until the person acts, the refusal persists.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "bindings_read",
        serialize_with = "bindings_write"
    )]
    #[ts(optional, as = "Option<Vec<MeshBinding>>")]
    #[schemars(length(max = 1000), extend("uniqueItems" = true))]
    pub bindings: Vec<MeshBinding>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

/// One device id and the Pen node it arrived through (see [MeshCache::bindings]). Unknown fields are kept.
#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeshBinding {
    /// The remote's R-E device id (MachineRef.nodeId rules).
    #[serde(serialize_with = "write_id")]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub device_id: String,
    /// The Pen 2 node id (26 lowercase base32 characters).
    #[serde(serialize_with = "write_pen_node")]
    #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
    pub pen_node_id: String,
    #[serde(serialize_with = "write_rfc3339")]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub first_seen_at: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for MeshBinding {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(deserialize_with = "read_id")]
            device_id: String,
            pen_node_id: String,
            first_seen_at: String,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let bad = || serde::de::Error::custom("invalid mesh binding");
        let raw = Raw::deserialize(d).map_err(|_| bad())?;
        if !valid_pen_node(&raw.pen_node_id) || !crate::serde_util::is_rfc3339(&raw.first_seen_at) {
            return Err(bad());
        }
        Ok(Self {
            device_id: raw.device_id,
            pen_node_id: raw.pen_node_id,
            first_seen_at: raw.first_seen_at,
            extra: raw.extra,
        })
    }
}
/// Reads a Pen 2 node id (trust_machine).
pub(crate) fn read_pen_node<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let id = String::deserialize(d)?;
    if valid_pen_node(&id) {
        Ok(id)
    } else {
        Err(serde::de::Error::custom("invalid pen node id"))
    }
}
/// A Pen 2 node id: 26 lowercase base32 characters (the reader and the writer share this rule).
fn valid_pen_node(id: &str) -> bool {
    id.len() == 26
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
}
fn write_pen_node<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if valid_pen_node(value) {
        serializer.serialize_str(value)
    } else {
        Err(serde::ser::Error::custom("invalid mesh binding"))
    }
}
fn write_rfc3339<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if crate::serde_util::is_rfc3339(value) {
        serializer.serialize_str(value)
    } else {
        Err(serde::ser::Error::custom("invalid mesh binding"))
    }
}
fn bindings_ok(values: &[MeshBinding]) -> bool {
    let mut nodes = std::collections::BTreeSet::new();
    values.len() <= 1000
        && values.windows(2).all(|w| w[0].device_id < w[1].device_id)
        && values.iter().all(|b| nodes.insert(b.pen_node_id.as_str()))
}
fn bindings_read<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<MeshBinding>, D::Error> {
    let values = Vec::<MeshBinding>::deserialize(d)
        .map_err(|_| serde::de::Error::custom("invalid mesh bindings"))?;
    if bindings_ok(&values) {
        Ok(values)
    } else {
        Err(serde::de::Error::custom("invalid mesh bindings"))
    }
}
fn bindings_write<S: Serializer>(values: &[MeshBinding], serializer: S) -> Result<S::Ok, S::Error> {
    if !bindings_ok(values) {
        return Err(serde::ser::Error::custom("invalid mesh bindings"));
    }
    values.serialize(serializer)
}
/// One cached machine and its last card and observation time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeshCacheEntry {
    pub machine: MeshCacheMachine,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ThreadCard")]
    pub last_card: Option<crate::ThreadCard>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "cache_timestamp_read",
        serialize_with = "crate::serde_util::rfc3339_opt::serialize"
    )]
    #[ts(optional)]
    #[schemars(with = "String", regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub last_seen_at: Option<String>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
/// Disk representation of a machine: future fields survive read and rewrite.
#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeshCacheMachine {
    #[serde(serialize_with = "write_id")]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
    #[serde(serialize_with = "write_text")]
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
        )
    )]
    pub name: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for MeshCacheMachine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(deserialize_with = "read_id")]
            node_id: String,
            #[serde(deserialize_with = "read_text")]
            name: String,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let raw =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid cache machine"))?;
        Ok(Self {
            node_id: raw.node_id,
            name: raw.name,
            extra: raw.extra,
        })
    }
}
fn cache_timestamp_read<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value =
        String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid timestamp"))?;
    if crate::serde_util::is_rfc3339(&value) {
        Ok(Some(value))
    } else {
        Err(serde::de::Error::custom("invalid timestamp"))
    }
}
fn cache_machines_read<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<MeshCacheEntry>, D::Error> {
    let values = Vec::<MeshCacheEntry>::deserialize(d)
        .map_err(|_| serde::de::Error::custom("invalid mesh cache"))?;
    if values.len() > 1000 {
        Err(serde::de::Error::custom("invalid mesh cache"))
    } else {
        Ok(values)
    }
}
fn cache_machines_write<S: Serializer>(
    values: &[MeshCacheEntry],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if values.len() > 1000 {
        return Err(serde::ser::Error::custom("invalid mesh cache"));
    }
    values.serialize(serializer)
}

crate::open_enum! { pub enum MachineLinkPhase { Idle => "idle", Connecting => "connecting", Connected => "connected", Reconnecting => "reconnecting", } }
crate::open_enum! { pub enum MachineLinkReason { Unreachable => "unreachable", Timeout => "timeout", Refused => "refused", Disconnected => "disconnected", } }
crate::open_enum! { pub enum MachineState { Online => "online", GoatOff => "goat_off", Offline => "offline", Blocked => "blocked", UpdateNeeded => "update_needed", } }
crate::open_enum! { pub enum DirectRoute { Lan => "lan", Tailscale => "tailscale", } }
crate::open_enum! {
    /// How a machine stayed on over its last 72 hours, as it observed itself (P15-9): `always_on` (72 hours observed with
    /// no off period of 20 minutes or more), `sleeps` (such an off period, for example a laptop's night, inside the
    /// last 72 hours) or `learning` (less than 72 hours observed).
    pub enum HostAvailability { AlwaysOn => "always_on", Sleeps => "sleeps", Learning => "learning", }
}
crate::open_enum! { pub enum MachinePath { Direct => "direct", Relay => "relay", } }
crate::open_enum! { pub enum MemberRole { Machine => "machine", Vm => "vm", Phone => "phone", Web => "web", Witness => "witness", } }
crate::open_enum! { pub enum HostOwner { App => "app", Service => "service", } }
crate::open_enum! { pub enum FleetAlertKind { Connection => "connection", Unreadable => "unreadable", Reach => "reach", ChildSetup => "child_setup", IdleBilling => "idle_billing", Responsive => "responsive", Storage => "storage", Strays => "strays", Identity => "identity", } }
crate::open_enum! { pub enum FleetAlertTone { Destructive => "destructive", Warning => "warning", Muted => "muted", } }
crate::open_enum! { pub enum FleetAlertActionKind { Retry => "retry", Compact => "compact", CleanUp => "clean_up", MemorySettings => "memory_settings", Storage => "storage", CloudMachines => "cloud_machines", } }

pub(crate) fn clean(value: &str) -> Option<&str> {
    let v = value.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    if v.is_empty()
        || v.encode_utf16().count() > 256
        || v.chars().any(char::is_control)
        || v.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(v)
    }
}
pub(crate) fn read_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid text"))?;
    clean(&s)
        .map(str::to_owned)
        .ok_or_else(|| serde::de::Error::custom("invalid text"))
}
pub(crate) fn write_text<S: Serializer>(s: &str, ser: S) -> Result<S::Ok, S::Error> {
    let s = clean(s).ok_or_else(|| serde::ser::Error::custom("invalid text"))?;
    ser.serialize_str(s)
}

pub(crate) fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')))
}
pub(crate) fn read_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d).map_err(|_| serde::de::Error::custom("invalid machine id"))?;
    if valid_id(&s) {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("invalid machine id"))
    }
}
pub(crate) fn write_id<S: Serializer>(s: &str, ser: S) -> Result<S::Ok, S::Error> {
    if valid_id(s) {
        ser.serialize_str(s)
    } else {
        Err(serde::ser::Error::custom("invalid machine id"))
    }
}
fn read_load<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    let v = Option::<f64>::deserialize(d)?;
    if v.is_some_and(|v| !v.is_finite() || v < 0.0) {
        Err(serde::de::Error::custom("invalid load"))
    } else {
        Ok(v)
    }
}
fn write_load<S: Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    if v.is_some_and(|v| !v.is_finite() || v < 0.0) {
        Err(serde::ser::Error::custom("invalid load"))
    } else {
        v.serialize(s)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineRef {
    #[serde(deserialize_with = "read_id", serialize_with = "write_id")]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
    #[serde(deserialize_with = "read_text", serialize_with = "write_text")]
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
        )
    )]
    pub name: String,
}
impl<'de> Deserialize<'de> for MachineRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(deserialize_with = "read_id", serialize_with = "write_id")]
            node_id: String,
            #[serde(deserialize_with = "read_text", serialize_with = "write_text")]
            name: String,
        }
        let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid MachineRef"))?;
        Ok(Self {
            node_id: r.node_id,
            name: r.name,
        })
    }
}

/// Link state is present when retry is supported for this bound remote machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineLinkStatus {
    pub phase: MachineLinkPhase,
    /// Next retry as a JSON-safe UNIX timestamp in milliseconds.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_nonnull"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub retry_at: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "MachineLinkReason")]
    pub reason: Option<MachineLinkReason>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineStatus {
    pub machine: MachineRef,
    pub state: MachineState,
    /// Presence advertises retry support for this bound remote; omitted for local and older hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "MachineLinkStatus")]
    pub link: Option<MachineLinkStatus>,
    /// Present when the host supports switching this machine on or off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub enabled: Option<bool>,
    /// True when this hub hides the machine from its fleet views (#4438): it is left out of thread lists across
    /// hosts, host status, placement and machine pickers until it is shown again. Omitted when not hidden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub path: Option<MachinePath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub direct_route: Option<DirectRoute>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::rfc3339_opt"
    )]
    #[ts(optional = nullable, as="Option<String>")]
    #[schemars(with="Option<String>", regex(pattern=crate::serde_util::RFC3339_PATTERN))]
    pub last_seen_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub version: Option<String>,
}
impl<'de> Deserialize<'de> for MachineStatus {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            machine: MachineRef,
            state: MachineState,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            link: Option<MachineLinkStatus>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            enabled: Option<bool>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            hidden: Option<bool>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            path: Option<MachinePath>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            direct_route: Option<DirectRoute>,
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                with = "crate::serde_util::rfc3339_opt"
            )]
            last_seen_at: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            version: Option<String>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid MachineStatus"))?;
        Ok(Self {
            machine: r.machine,
            state: r.state,
            link: r.link,
            enabled: r.enabled,
            hidden: r.hidden,
            path: r.path,
            direct_route: r.direct_route,
            last_seen_at: r.last_seen_at,
            version: r.version,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSample {
    pub cpu_percent: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub memory_used_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub memory_total_bytes: u64,
    #[serde(deserialize_with = "read_load", serialize_with = "write_load")]
    #[schemars(with = "crate::serde_util::Nullable<f64>", range(min = 0.0))]
    pub load_per_core: Option<f64>,
    pub disk: HostDiskPressure,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u32>")]
    pub max_threads: Option<u32>,
    // Heavy-work slots the machine holds (admitted runs, parked ones included, plus workspace
    // preparations). Always written; read as 0 when a peer omits it.
    pub heavy_slots: u32,
    pub pressure: HostPressure,
    pub admission: HostAdmission,
    /// Folders on that machine whose disk checks do not answer (P0 2026-12-05), at most 32; absent
    /// when none (and from hosts before it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<HostFolderNotResponding>>")]
    #[schemars(length(max = 32))]
    pub folders_not_responding: Vec<HostFolderNotResponding>,
    /// How this machine stayed on over its last 72 hours (P15-9); absent from hosts before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "HostAvailability")]
    pub availability: Option<HostAvailability>,
    /// The agents using most here, by memory then CPU, at most [HOST_TOP_AGENTS_MAX]; absent when
    /// none is measured (and from hosts before it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<HostAgentLoad>>")]
    #[schemars(length(max = 8))]
    pub top_agents: Vec<HostAgentLoad>,
    /// Where an agent could move while this machine is under pressure; set by the host that sends
    /// the fleet feed, from the machines it sees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "HostOffloadRecommendation")]
    pub offload_plan: Option<HostOffloadRecommendation>,
}
impl<'de> Deserialize<'de> for HostSample {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            cpu_percent: u32,
            #[serde(with = "crate::serde_util::safe_u64")]
            memory_used_bytes: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            memory_total_bytes: u64,
            #[serde(deserialize_with = "read_load", serialize_with = "write_load")]
            load_per_core: Option<f64>,
            disk: HostDiskPressure,
            #[serde(deserialize_with = "crate::serde_util::required_nullable")]
            max_threads: Option<u32>,
            #[serde(default)]
            heavy_slots: u32,
            pressure: HostPressure,
            admission: HostAdmission,
            #[serde(default)]
            folders_not_responding: Vec<HostFolderNotResponding>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            availability: Option<HostAvailability>,
            #[serde(default)]
            top_agents: Vec<HostAgentLoad>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            offload_plan: Option<HostOffloadRecommendation>,
        }
        let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid HostSample"))?;
        if r.folders_not_responding.len() > 32 || r.top_agents.len() > HOST_TOP_AGENTS_MAX {
            return Err(serde::de::Error::custom("invalid HostSample"));
        }
        Ok(Self {
            cpu_percent: r.cpu_percent,
            memory_used_bytes: r.memory_used_bytes,
            memory_total_bytes: r.memory_total_bytes,
            load_per_core: r.load_per_core,
            disk: r.disk,
            max_threads: r.max_threads,
            heavy_slots: r.heavy_slots,
            pressure: r.pressure,
            admission: r.admission,
            folders_not_responding: r.folders_not_responding,
            availability: r.availability,
            top_agents: r.top_agents,
            offload_plan: r.offload_plan,
        })
    }
}

mod agents;
mod fleet;
mod host;

pub use agents::*;
pub use fleet::*;
pub use host::*;
