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
        }
        let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid HostSample"))?;
        if r.folders_not_responding.len() > 32 {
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
        })
    }
}

/// Counts maintained by the host. Each thread counts once: attention wins over running.
/// Attention means openAsks + openResends > 0 (usage_limit excluded); running means a live run.
/// Agent rows use card.engine.providerInstanceId, with labels supplied by the providers feed.
/// Agents are sorted by running descending, then instanceId ascending; at most 32 are sent.
/// `counters` (P1, absent from older hosts) is the host's authoritative per-thread tally ([ThreadCounters]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetMachineWork {
    pub running: u32,
    pub attention: u32,
    #[serde(serialize_with = "write_agents")]
    #[schemars(length(max = 32))]
    pub agents: Vec<FleetAgentWork>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadCounters")]
    pub counters: Option<ThreadCounters>,
}
impl<'de> Deserialize<'de> for FleetMachineWork {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            running: u32,
            attention: u32,
            agents: Vec<FleetAgentWork>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            counters: Option<ThreadCounters>,
        }
        let r = Raw::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid FleetMachineWork"))?;
        if r.agents.len() > 32 {
            return Err(serde::de::Error::custom("invalid FleetMachineWork"));
        }
        Ok(Self {
            running: r.running,
            attention: r.attention,
            agents: r.agents,
            counters: r.counters,
        })
    }
}

/// The host's authoritative thread counters (P1 of the 3-plane fleet sync, owner 2026-12-08): kept by the host
/// that runs the threads from every card change and removal, and rebuilt from its thread store at start, after a
/// missed card and periodically, so a UI never counts the cards it happens to hold. Only this host's own threads
/// count (a relayed remote card never does). Each thread is in at most one of `running` and `attention` (attention
/// wins, as in [FleetMachineWork]); a fenced thread counts as stopped.
///
/// - `completed`: not running, not needing the person, not queued, not archived, and its last run finished
///   (`latestRunOutcome` set, or status `failed`), whatever the outcome.
/// - `completedUnread`: of `completed`, the ones with `unread`.
/// - `failed`: of `completed`, the ones whose last run failed (outcome or status `failed`), read or not.
/// - `total`: every thread the host's store holds (archived included, deleted excluded).
///
/// Every transition (a `running` -> `completed` move is one: `{running: -1, completed: +1}`) takes the next
/// `counterSeq` within one `storeEpoch` (the host's card index epoch, new each time the store opens). A client
/// replaces its counters when `storeEpoch` differs from the one it holds, and within one epoch applies only a
/// higher `counterSeq` (never a max of the counts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCounters {
    pub store_epoch: crate::ids::Epoch,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub counter_seq: u64,
    pub running: u32,
    pub attention: u32,
    pub completed: u32,
    pub completed_unread: u32,
    pub failed: u32,
    pub total: u32,
}
fn write_agents<S: Serializer>(
    agents: &[FleetAgentWork],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if agents.len() > 32 {
        return Err(serde::ser::Error::custom("invalid FleetMachineWork"));
    }
    agents.serialize(serializer)
}
/// One provider instance's share of host-maintained work counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetAgentWork {
    #[serde(serialize_with = "write_instance_id")]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub instance_id: crate::ProviderInstanceId,
    pub running: u32,
    pub attention: u32,
}
fn write_instance_id<S: Serializer>(
    id: &crate::ProviderInstanceId,
    s: S,
) -> Result<S::Ok, S::Error> {
    write_id(id.as_str(), s)
}
impl<'de> Deserialize<'de> for FleetAgentWork {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(deserialize_with = "read_id")]
            instance_id: String,
            running: u32,
            attention: u32,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid FleetAgentWork"))?;
        Ok(Self {
            instance_id: r.instance_id.into(),
            running: r.running,
            attention: r.attention,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetMachine {
    pub status: MachineStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub sample: Option<HostSample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub cached: Option<bool>,
    /// Host-maintained counts, never computed by a UI walk over threads.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "FleetMachineWork")]
    pub work: Option<FleetMachineWork>,
    /// The machine's live heads (Plane ①, FLEET-WIRE-2): its `running` and `needs_you` threads as the hub last
    /// verified them, held without a card link. Absent when the hub holds no digest for the machine (an older peer,
    /// or none pulled yet).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "FleetLiveHeads")]
    pub live_heads: Option<FleetLiveHeads>,
}
impl<'de> Deserialize<'de> for FleetMachine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            status: MachineStatus,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            sample: Option<HostSample>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            cached: Option<bool>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            work: Option<FleetMachineWork>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            live_heads: Option<FleetLiveHeads>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid FleetMachine"))?;
        Ok(Self {
            status: r.status,
            sample: r.sample,
            cached: r.cached,
            work: r.work,
            live_heads: r.live_heads,
        })
    }
}

/// Most heads one machine's [FleetLiveHeads] carries (goat2-mesh `MAX_LIVE_HEADS_PER_MACHINE`).
pub const MAX_FLEET_LIVE_HEADS: usize = 256;

/// A live head's state; `needs_you` ranks ahead of `running`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetLiveHeadStatus {
    NeedsYou,
    Running,
}

/// One live thread of a machine as the fleet sees it without a card link (goat2-mesh `LiveHead`, same JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetLiveHead {
    pub thread_id: String,
    /// At most 48 characters.
    pub title_short: String,
    pub status: FleetLiveHeadStatus,
    pub provider_instance_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub launched_by_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub needs_you_kind: Option<String>,
    /// 16 hex characters; changes when a new request opens (the request text never crosses the fleet plane).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_hash: Option<String>,
    /// `floor(updatedAt seconds / 30)`: token streaming inside a bucket never changes a head.
    #[serde(rename = "activityBucket30s", with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub activity_bucket_30s: u64,
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(optional, as = "Option<bool>")]
    pub unread_attention: bool,
}

/// A machine's published live heads (Plane ①) as the hub verified them: heads sorted by `threadId`, at most
/// [MAX_FLEET_LIVE_HEADS]; `overflow` counts live threads the machine's cap left out. `(storeEpoch, digestSeq)` only
/// grows for one machine, and `contentHash` (64 lowercase hex, SHA-256) changes exactly when heads or overflow do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetLiveHeads {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub store_epoch: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub digest_seq: u64,
    #[schemars(length(max = 256))]
    pub heads: Vec<FleetLiveHead>,
    pub overflow: u32,
    #[schemars(regex(pattern = r"^[0-9a-f]{64}$"))]
    pub content_hash: String,
}
impl<'de> Deserialize<'de> for FleetLiveHeads {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            #[serde(with = "crate::serde_util::safe_u64")]
            store_epoch: u64,
            #[serde(with = "crate::serde_util::safe_u64")]
            digest_seq: u64,
            heads: Vec<FleetLiveHead>,
            overflow: u32,
            content_hash: String,
        }
        let invalid = || serde::de::Error::custom("invalid FleetLiveHeads");
        let r = Raw::deserialize(d).map_err(|_| invalid())?;
        let hash_ok = r.content_hash.len() == 64
            && r.content_hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if r.heads.len() > MAX_FLEET_LIVE_HEADS || !hash_ok {
            return Err(invalid());
        }
        Ok(Self {
            store_epoch: r.store_epoch,
            digest_seq: r.digest_seq,
            heads: r.heads,
            overflow: r.overflow,
            content_hash: r.content_hash,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetSnapshot {
    pub machines: Vec<FleetMachine>,
    /// Relay usage, when readings are available. Thresholds are informational; no traffic is stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "FleetRelayUsage")]
    pub relay: Option<FleetRelayUsage>,
    /// Alerts only the host knows (R-D; lane C 2026-11-30): today FleetAlertKind identity, a machine whose mesh hello
    /// was refused. Alerts a client can derive from `machines` (connection, telemetry and the rest, v1
    /// fleetTelemetry.ts fleetAlerts) stay client-derived and are never sent here, so nothing shows twice; the client
    /// shows the union keyed by `key`, the host's alert winning a clash. For an identity alert, `machine.nodeId` is the
    /// refused Pen node id (a device id everywhere else) with the fixed name "Unknown machine", `key` is
    /// "<penNodeId>:identity", label and detail are fixed text for the one reason (never a string the peer sent), and
    /// `holder` is the machine this host has bound to the claimed device id (from its own list); `action` stays absent.
    /// R-E shows the holder's row and asks for an explicit confirmation before sending trust_machine; "Forget device"
    /// on a machine row sends forget_machine (device ids only, with its 5-minute hold). Absent when empty (null is invalid), at
    /// most 256, sorted by key, keys unique, checked on read and on write. Kept in host memory only. An identity alert
    /// clears when that node's next hello is accepted, when trust_machine moves the device id to it, or when the node
    /// leaves the mesh; forgetting a device clears no other node's alert (each is decided again on its next hello).
    /// `holder` is set only on identity alerts. The identity reasons and their fixed details:
    /// - device id held by another node: "Refused: the device id it named is bound to another Pen node", with holder;
    /// - node named another device id before: "Refused: this Pen node named a different device id before", no holder;
    /// - binding table full: "Refused: this host holds the most machines it can bind", no holder.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "alerts_write"
    )]
    #[ts(optional, as = "Option<Vec<FleetAlert>>")]
    #[schemars(length(max = 256), extend("uniqueItems" = true))]
    pub alerts: Vec<FleetAlert>,
    /// The replicated control record as this host sees it (P4-15): state, term, leader, Home, voters and quorum.
    /// Absent while this host runs no control record (disabled or stopped); null is invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "crate::FleetControlPlane")]
    pub control_plane: Option<crate::FleetControlPlane>,
    /// The Home machine and the voters behind it, once the control record has set Home (P4-15). Absent otherwise;
    /// null is invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "crate::FleetHome")]
    pub home: Option<crate::FleetHome>,
}
impl<'de> Deserialize<'de> for FleetSnapshot {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            machines: Vec<FleetMachine>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            relay: Option<FleetRelayUsage>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            alerts: Option<Vec<FleetAlert>>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            control_plane: Option<crate::FleetControlPlane>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            home: Option<crate::FleetHome>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid FleetSnapshot"))?;
        let alerts = r.alerts.unwrap_or_default();
        if !alerts_ok(&alerts) {
            return Err(serde::de::Error::custom("invalid FleetSnapshot"));
        }
        Ok(Self {
            machines: r.machines,
            relay: r.relay,
            alerts,
            control_plane: r.control_plane,
            home: r.home,
        })
    }
}

/// Daily relay readings for bound devices. Thresholds warn only and never stop traffic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetRelayUsage {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub bytes_today: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub cap_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub device_warning_bytes: u64,
    #[serde(with = "relay_map")]
    #[ts(type = "Record<string, number>")]
    #[schemars(schema_with = "relay_map_schema")]
    pub per_machine_bytes: std::collections::BTreeMap<String, u64>,
}

fn relay_map_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"object", "maxProperties":1000,
        "propertyNames":{"minLength":1,"maxLength":256,"pattern":r"^[A-Za-z0-9][A-Za-z0-9._-]*$"},
        "additionalProperties":{"type":"integer","minimum":0,"maximum":9007199254740991_u64}})
}

mod relay_map {
    use super::*;
    use std::collections::BTreeMap;
    fn valid(map: &BTreeMap<String, u64>) -> bool {
        map.len() <= 1000
            && map
                .iter()
                .all(|(k, v)| valid_id(k) && *v <= crate::limits::MAX_SAFE_WIRE_INTEGER)
    }
    pub fn serialize<S: Serializer>(map: &BTreeMap<String, u64>, s: S) -> Result<S::Ok, S::Error> {
        if !valid(map) {
            return Err(serde::ser::Error::custom("invalid relay readings"));
        }
        map.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, u64>, D::Error> {
        let map = BTreeMap::deserialize(d)?;
        if !valid(&map) {
            return Err(serde::de::Error::custom("invalid relay readings"));
        }
        Ok(map)
    }
}
/// At most 256 alerts, sorted by key, keys unique.
fn alerts_ok(alerts: &[FleetAlert]) -> bool {
    alerts.len() <= 256 && alerts.windows(2).all(|w| w[0].key < w[1].key)
}
fn alerts_write<S: Serializer>(alerts: &[FleetAlert], serializer: S) -> Result<S::Ok, S::Error> {
    if !alerts_ok(alerts) {
        return Err(serde::ser::Error::custom("invalid FleetSnapshot"));
    }
    alerts.serialize(serializer)
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetAlert {
    pub kind: FleetAlertKind,
    pub tone: FleetAlertTone,
    pub machine: MachineRef,
    pub key: String,
    pub label: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub action: Option<FleetAlertAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub lines: Option<Vec<String>>,
    /// For an identity alert: the machine this host has bound to the device id the refused node claimed, taken from
    /// this host's own machine list (never from the refused peer); absent when that id is unbound (R-D). Absent-only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "MachineRef")]
    pub holder: Option<MachineRef>,
}
impl<'de> Deserialize<'de> for FleetAlert {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            kind: FleetAlertKind,
            tone: FleetAlertTone,
            machine: MachineRef,
            key: String,
            label: String,
            detail: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            action: Option<FleetAlertAction>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            lines: Option<Vec<String>>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            holder: Option<MachineRef>,
        }
        let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid FleetAlert"))?;
        Ok(Self {
            kind: r.kind,
            tone: r.tone,
            machine: r.machine,
            key: r.key,
            label: r.label,
            detail: r.detail,
            action: r.action,
            lines: r.lines,
            holder: r.holder,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetAlertAction {
    pub kind: FleetAlertActionKind,
    pub environment_id: String,
}
impl<'de> Deserialize<'de> for FleetAlertAction {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            kind: FleetAlertActionKind,
            environment_id: String,
        }
        let r = Raw::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid FleetAlertAction"))?;
        Ok(Self {
            kind: r.kind,
            environment_id: r.environment_id,
        })
    }
}

/// Compact fixed-field summary: even maximal u32 values serialize well below 256 UTF-8 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetSummary {
    pub waiting: u32,
    pub running: u32,
    pub goat_running: bool,
}
impl<'de> Deserialize<'de> for FleetSummary {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            waiting: u32,
            running: u32,
            goat_running: bool,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid FleetSummary"))?;
        Ok(Self {
            waiting: r.waiting,
            running: r.running,
            goat_running: r.goat_running,
        })
    }
}

/// Compact per-machine summary carried by `HostFrame::FleetSummary` and `HostFrame::FleetDelta`.
/// Count fields are omitted when unknown (never fabricated as a measured 0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetMachineSummary {
    pub machine: MachineRef,
    pub state: MachineState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub path: Option<MachinePath>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub running: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub waiting: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub threads: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub agents: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub cached: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub last_seen_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub version: Option<String>,
    /// `MachineStatus.enabled`: present when the host supports switching this machine on or off, `false` when it is
    /// switched Off here (#4778). A switched-off machine can still read `online` while Pen sees it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub enabled: Option<bool>,
    /// `MachineStatus.hidden` (#4438): true when this hub hides the machine from its fleet views; omitted when shown.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub hidden: Option<bool>,
    /// The machine's authoritative thread counters (`work.counters`, P1); absent when its host does not send them.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadCounters")]
    pub counters: Option<ThreadCounters>,
    /// The machine's live heads (Plane ①; [FleetMachine]'s `liveHeads`), so a summary lists every busy machine's
    /// running and waiting threads without a card link. Absent when the hub holds none for it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "FleetLiveHeads")]
    pub live_heads: Option<FleetLiveHeads>,
}

/// Peer supports placed remote starts on the Pen stream.
pub const MESH_CAP_PLACEMENT_START: &str = "placement.start/1";

/// Most provider instances one [FleetMachineUsage] carries (lane goat2_p6_fleet_usage).
pub const MAX_FLEET_USAGE_PROVIDERS: usize = 64;

/// One provider instance's latest limits on one machine, as that machine's host reported them in
/// its status (`PeerHostStatus.providers[].usage`, or this host's own providers list). The
/// account is [crate::ProviderWireUsage::account_key]; a UI merges readings across machines only
/// on equal keys (docs/lanes/goat2_p6_fleet_usage.md section 3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetProviderUsage {
    #[schemars(length(min = 1, max = 256))]
    pub instance_id: String,
    #[schemars(length(min = 1, max = 256))]
    pub driver: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    pub usage: crate::ProviderWireUsage,
}

/// One machine's provider limits for `subscribe_fleet_usage` (`fleet_usage` and `fleet_usage_delta`).
/// Only machines with at least one provider reading are listed. `state` is the machine's state as
/// the fleet shows it; `lastSeenAt` is when this host last heard from it (absent for this machine
/// itself), so a reading from a machine gone offline keeps showing with its age. `providers` is
/// sorted by instance id, at most [MAX_FLEET_USAGE_PROVIDERS].
#[derive(Debug, Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetMachineUsage {
    pub machine: MachineRef,
    pub state: MachineState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_seen_at: Option<String>,
    #[schemars(length(max = 64))]
    pub providers: Vec<FleetProviderUsage>,
}
impl<'de> Deserialize<'de> for FleetMachineUsage {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            machine: MachineRef,
            state: MachineState,
            #[serde(default)]
            last_seen_at: Option<String>,
            providers: Vec<FleetProviderUsage>,
        }
        let r = Raw::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid FleetMachineUsage"))?;
        if r.providers.len() > MAX_FLEET_USAGE_PROVIDERS {
            return Err(serde::de::Error::custom("invalid FleetMachineUsage"));
        }
        Ok(Self {
            machine: r.machine,
            state: r.state,
            last_seen_at: r.last_seen_at,
            providers: r.providers,
        })
    }
}

/// Maximum capabilities advertised in a single `MeshHello` frame.
pub const MESH_HELLO_MAX_CAPABILITIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MeshHello {
    #[schemars(range(min = 1))]
    pub protocol_version: u32,
    #[schemars(range(min = 1))]
    pub min_protocol_version: u32,
    #[schemars(with = "Vec<MeshText>", length(max = 256))]
    pub capabilities: Vec<String>,
    #[schemars(with = "MeshText")]
    pub host_version: String,
}

// Schema-only wrapper: serde normalizes the underlying strings in MeshHello.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct MeshText(
    #[schemars(
        length(min = 1, max = 256),
        regex(
            pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029][^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
        )
    )]
    String,
);
fn clean_mesh_text(value: &str) -> Option<&str> {
    if value.chars().any(char::is_control) || value.contains(['\u{2028}', '\u{2029}']) {
        None
    } else {
        clean(value)
    }
}
impl<'de> Deserialize<'de> for MeshHello {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            protocol_version: u32,
            min_protocol_version: u32,
            capabilities: Vec<String>,
            host_version: String,
        }
        let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid mesh hello"))?;
        if r.protocol_version == 0
            || r.min_protocol_version == 0
            || r.min_protocol_version > r.protocol_version
            || r.capabilities.len() > MESH_HELLO_MAX_CAPABILITIES
            || r.capabilities.iter().any(|x| clean_mesh_text(x).is_none())
            || clean_mesh_text(&r.host_version).is_none()
        {
            return Err(serde::de::Error::custom("invalid mesh hello"));
        }
        Ok(Self {
            protocol_version: r.protocol_version,
            min_protocol_version: r.min_protocol_version,
            capabilities: r
                .capabilities
                .iter()
                .map(|s| clean_mesh_text(s).unwrap().to_owned())
                .collect(),
            host_version: clean_mesh_text(&r.host_version).unwrap().to_owned(),
        })
    }
}
/// Disk-only token-bearing record. Never put this on a wire frame.
#[derive(Clone, PartialEq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostJsonFile {
    pub pid: u32,
    #[schemars(range(min = -2147483648, max = 2147483647))]
    pub pgid: i32,
    pub port: u16,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub token: Option<String>,
    /// The desktop tab relay credential (P3-S, [crate::screen_relay]): Electron main reads it to
    /// send desktop_screen_attach. Secret, like token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub screen_relay_credential: Option<String>,
    #[serde(default)]
    #[ts(optional, as = "Option<String>")]
    pub instance: String,
    #[serde(default = "default_owner")]
    #[ts(optional, as = "Option<HostOwner>")]
    pub owner: HostOwner,
    #[serde(default)]
    #[ts(optional, as = "Option<String>")]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub identity: Option<String>,
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<HostEngineGroup>>")]
    pub engine_groups: Vec<HostEngineGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub owner_id: Option<String>,
    #[serde(default, with = "crate::serde_util::safe_u64")]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "u64")]
    pub started_at_ms: u64,
    #[serde(default)]
    #[ts(optional, as = "Option<String>")]
    pub data_dir: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for HostJsonFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pid: u32,
            pgid: i32,
            port: u16,
            #[serde(with = "crate::serde_util::safe_u64")]
            generation: u64,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            token: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            screen_relay_credential: Option<String>,
            #[serde(default)]
            instance: String,
            #[serde(default = "default_owner")]
            owner: HostOwner,
            #[serde(default)]
            version: String,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            identity: Option<String>,
            #[serde(default)]
            engine_groups: Vec<HostEngineGroup>,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            owner_id: Option<String>,
            #[serde(default, with = "crate::serde_util::safe_u64")]
            started_at_ms: u64,
            #[serde(default)]
            data_dir: String,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid HostJsonFile"))?;
        Ok(Self {
            pid: r.pid,
            pgid: r.pgid,
            port: r.port,
            generation: r.generation,
            token: r.token,
            screen_relay_credential: r.screen_relay_credential,
            instance: r.instance,
            owner: r.owner,
            version: r.version,
            identity: r.identity,
            engine_groups: r.engine_groups,
            owner_id: r.owner_id,
            started_at_ms: r.started_at_ms,
            data_dir: r.data_dir,
            extra: r.extra,
        })
    }
}

fn default_owner() -> HostOwner {
    HostOwner::App
}
impl std::fmt::Debug for HostJsonFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostJsonFile(<redacted>)")
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostEngineGroup {
    #[schemars(range(min = -2147483648, max = 2147483647))]
    pub pgid: i32,
    pub identity: String,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for HostEngineGroup {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            pgid: i32,
            identity: String,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid HostEngineGroup"))?;
        Ok(Self {
            pgid: r.pgid,
            identity: r.identity,
            extra: r.extra,
        })
    }
}

/// A line of server-owner.log, never a wire frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServerOwnerLogLine {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    pub owner: String,
    pub instance: String,
    pub pid: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub started_at_ms: u64,
}
impl<'de> Deserialize<'de> for ServerOwnerLogLine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            #[serde(with = "crate::serde_util::safe_u64")]
            generation: u64,
            owner: String,
            instance: String,
            pid: u32,
            #[serde(with = "crate::serde_util::safe_u64")]
            started_at_ms: u64,
        }
        let r = Raw::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid ServerOwnerLogLine"))?;
        Ok(Self {
            generation: r.generation,
            owner: r.owner,
            instance: r.instance,
            pid: r.pid,
            started_at_ms: r.started_at_ms,
        })
    }
}

impl Serialize for MeshHello {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        if self.protocol_version == 0
            || self.min_protocol_version == 0
            || self.min_protocol_version > self.protocol_version
            || self.capabilities.len() > MESH_HELLO_MAX_CAPABILITIES
            || self
                .capabilities
                .iter()
                .any(|x| clean_mesh_text(x).is_none())
            || clean_mesh_text(&self.host_version).is_none()
        {
            return Err(serde::ser::Error::custom("invalid mesh hello"));
        }
        let mut out = serializer.serialize_struct("MeshHello", 4)?;
        out.serialize_field("protocolVersion", &self.protocol_version)?;
        out.serialize_field("minProtocolVersion", &self.min_protocol_version)?;
        let capabilities: Vec<&str> = self
            .capabilities
            .iter()
            .map(|s| clean_mesh_text(s).unwrap())
            .collect();
        out.serialize_field("capabilities", &capabilities)?;
        out.serialize_field("hostVersion", clean_mesh_text(&self.host_version).unwrap())?;
        out.end()
    }
}
