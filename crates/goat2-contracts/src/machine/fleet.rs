//! Fleet status, counters, alerts, and usage contracts.

use super::*;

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
    /// The Pen 2 node this remote machine is bound to (26 lowercase base32 characters): the id `code_join_start`
    /// answers with and an account approval names (`qrApproverNodeId`), so a client can find the machine a join
    /// handshake named without matching names (#5550, #5551). Absent for this machine and from older hosts.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_pen_node_opt"
    )]
    #[ts(optional = nullable)]
    #[schemars(regex(pattern = r"^[a-z2-7]{26}$"))]
    pub pen_node_id: Option<String>,
}
fn write_pen_node_opt<S: Serializer>(value: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(id) => super::write_pen_node(id, s),
        None => s.serialize_none(),
    }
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
            #[serde(default)]
            pen_node_id: Option<String>,
        }
        let r =
            Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid FleetMachine"))?;
        if r.pen_node_id
            .as_deref()
            .is_some_and(|id| !super::valid_pen_node(id))
        {
            return Err(serde::de::Error::custom("invalid FleetMachine"));
        }
        Ok(Self {
            status: r.status,
            sample: r.sample,
            cached: r.cached,
            work: r.work,
            live_heads: r.live_heads,
            pen_node_id: r.pen_node_id,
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
    /// The settings page of the app where a person deals with it (`/settings/machines`). Absent-only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub settings_deep_link: Option<String>,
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
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            settings_deep_link: Option<String>,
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
            settings_deep_link: r.settings_deep_link,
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
    #[ts(as = "crate::usage_schema::ProviderWireUsage")]
    #[schemars(with = "crate::usage_schema::ProviderWireUsage")]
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
