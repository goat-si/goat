//! Normalized host & machine catalog with atomic snapshot diffing and direct-hint persistence.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::indexes::js_trim;
use crate::routing::{HostEnvironmentId, RoutingError};

use super::types::{
    CatalogDiff, CatalogHostEntry, CatalogMachineSummary, DirectAddressHint, DrainState, HostRole,
    MAX_CATALOG_HOSTS, MAX_DIRECT_ADDRESSES_PER_HOST, MachineConnectionKind, PeerReachability,
    RoutePreference, SupervisorError,
};

/// Schema version for persisted non-secret direct address hints.
pub const DIRECT_HINTS_SCHEMA_VERSION: u32 = 1;

/// Maximum serialized JSON payload accepted by [`HostCatalog::import_direct_hints_json`].
/// Sized so a worst-case 256-host x 16-max-hostname catalog export always round-trips cleanly.
pub const MAX_DIRECT_HINTS_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Maximum UTF-8 byte length of a normalized `environment_id` or `display_name`.
pub const MAX_HOST_IDENT_BYTES: usize = 128;

/// Maximum UTF-8 byte length of `server_version`.
pub const MAX_SERVER_VERSION_BYTES: usize = 64;

/// Maximum RFC 1123 hostname / IP address length in bytes.
pub const MAX_DIRECT_ADDRESS_BYTES: usize = 253;

/// Input payload for upserting or reconciling a catalog host entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogHostInput {
    pub environment_id: String,
    pub display_name: String,
    pub role: HostRole,
    pub connection_kind: MachineConnectionKind,
    pub is_hub: bool,
    pub enabled: bool,
    pub reachability: PeerReachability,
    pub server_version: Option<String>,
    pub drain_state: DrainState,
    pub route_preference: RoutePreference,
    pub direct_addresses: Vec<DirectAddressHint>,
    pub last_seen_ms: Option<u64>,
}

/// Non-secret direct address persistence record per environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedHostDirectHints {
    pub environment_id: String,
    pub route_preference: RoutePreference,
    pub direct_addresses: Vec<DirectAddressHint>,
}

/// Versioned non-secret payload for persisting direct hints across app restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectHintsPersistencePayload {
    pub schema_version: u32,
    pub hosts: Vec<PersistedHostDirectHints>,
}

/// Normalized, revisioned host/machine catalog.
#[derive(Debug, Default)]
pub struct HostCatalog {
    hosts: BTreeMap<String, CatalogHostEntry>,
    revision: u64,
}

impl HostCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn len(&self) -> usize {
        self.hosts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    pub fn get(&self, environment_id: &str) -> Option<&CatalogHostEntry> {
        self.hosts.get(environment_id)
    }

    pub fn entries(&self) -> Vec<CatalogHostEntry> {
        self.hosts.values().cloned().collect()
    }

    pub fn summaries(&self) -> Vec<CatalogMachineSummary> {
        self.hosts
            .values()
            .map(CatalogHostEntry::to_summary)
            .collect()
    }

    pub fn summary(&self, environment_id: &str) -> Option<CatalogMachineSummary> {
        self.hosts
            .get(environment_id)
            .map(CatalogHostEntry::to_summary)
    }

    /// Reconcile the full authoritative host snapshot atomically, returning only real changes.
    pub fn apply_snapshot(
        &mut self,
        inputs: Vec<CatalogHostInput>,
    ) -> Result<CatalogDiff, SupervisorError> {
        let mut normalized = BTreeMap::new();
        for input in inputs {
            let entry = normalize_host_input(input, 0)?;
            normalized.insert(entry.environment_id.clone(), entry);
        }
        if normalized.len() > MAX_CATALOG_HOSTS {
            return Err(SupervisorError::InvalidInput {
                field: "snapshot".into(),
                reason: format!("exceeds maximum catalog size of {MAX_CATALOG_HOSTS}"),
            });
        }

        let removed: Vec<String> = self
            .hosts
            .keys()
            .filter(|id| !normalized.contains_key(*id))
            .cloned()
            .collect();

        let mut added = Vec::new();
        let mut updated = Vec::new();

        for (id, candidate) in &normalized {
            match self.hosts.get(id) {
                None => added.push(candidate.clone()),
                Some(existing) if !host_fields_equal(existing, candidate) => {
                    updated.push(candidate.clone());
                }
                Some(_) => {}
            }
        }

        if added.is_empty() && updated.is_empty() && removed.is_empty() {
            return Ok(CatalogDiff {
                revision: self.revision,
                added,
                updated,
                removed,
            });
        }

        self.revision = self.revision.saturating_add(1);
        let rev = self.revision;

        for id in &removed {
            self.hosts.remove(id);
        }
        for entry in &mut added {
            entry.revision = rev;
            self.hosts
                .insert(entry.environment_id.clone(), entry.clone());
        }
        for entry in &mut updated {
            entry.revision = rev;
            self.hosts
                .insert(entry.environment_id.clone(), entry.clone());
        }

        Ok(CatalogDiff {
            revision: rev,
            added,
            updated,
            removed,
        })
    }

    /// Insert or update a single host entry. Returns `Ok(Some(entry))` only when state changed.
    pub fn upsert_host(
        &mut self,
        input: CatalogHostInput,
    ) -> Result<Option<CatalogHostEntry>, SupervisorError> {
        let mut candidate = normalize_host_input(input, 0)?;
        if let Some(existing) = self.hosts.get(&candidate.environment_id) {
            if host_fields_equal(existing, &candidate) {
                return Ok(None);
            }
        } else if self.hosts.len() >= MAX_CATALOG_HOSTS {
            return Err(SupervisorError::InvalidInput {
                field: "environment_id".into(),
                reason: format!("catalog host limit ({MAX_CATALOG_HOSTS}) reached"),
            });
        }

        self.revision = self.revision.saturating_add(1);
        candidate.revision = self.revision;
        self.hosts
            .insert(candidate.environment_id.clone(), candidate.clone());
        Ok(Some(candidate))
    }

    /// Remove a host from the catalog. Returns `true` when it existed and incremented revision.
    pub fn remove_host(&mut self, environment_id: &str) -> bool {
        if self.hosts.remove(environment_id).is_some() {
            self.revision = self.revision.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Update a host's direct address hints and optional route preference.
    pub fn update_direct_addresses(
        &mut self,
        environment_id: &str,
        addresses: Vec<DirectAddressHint>,
        route_preference: Option<RoutePreference>,
    ) -> Result<Option<CatalogHostEntry>, SupervisorError> {
        let clean_addresses = normalize_direct_addresses(addresses)?;
        let Some(existing) = self.hosts.get(environment_id) else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        let next_pref = route_preference.unwrap_or(existing.route_preference);
        if existing.direct_addresses == clean_addresses && existing.route_preference == next_pref {
            return Ok(None);
        }
        self.revision = self.revision.saturating_add(1);
        let rev = self.revision;
        let Some(entry) = self.hosts.get_mut(environment_id) else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        entry.direct_addresses = clean_addresses;
        entry.route_preference = next_pref;
        entry.revision = rev;
        Ok(Some(entry.clone()))
    }

    /// Update observed peer reachability and drain state for a known host.
    pub fn update_host_health(
        &mut self,
        environment_id: &str,
        reachability: PeerReachability,
        drain_state: DrainState,
        server_version: Option<String>,
        last_seen_ms: Option<u64>,
    ) -> Result<Option<CatalogHostEntry>, SupervisorError> {
        let clean_version = normalize_server_version(server_version)?;
        let Some(existing) = self.hosts.get(environment_id) else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        if existing.reachability == reachability
            && existing.drain_state == drain_state
            && existing.server_version == clean_version
            && existing.last_seen_ms == last_seen_ms
        {
            return Ok(None);
        }
        self.revision = self.revision.saturating_add(1);
        let rev = self.revision;
        let Some(entry) = self.hosts.get_mut(environment_id) else {
            return Err(SupervisorError::MachineNotFound {
                environment_id: environment_id.to_owned(),
            });
        };
        entry.reachability = reachability;
        entry.drain_state = drain_state;
        entry.server_version = clean_version;
        entry.last_seen_ms = last_seen_ms;
        entry.revision = rev;
        Ok(Some(entry.clone()))
    }

    /// Export non-secret direct address hints & route preferences as canonical JSON.
    pub fn export_direct_hints_json(&self) -> Result<String, SupervisorError> {
        let payload = DirectHintsPersistencePayload {
            schema_version: DIRECT_HINTS_SCHEMA_VERSION,
            hosts: self
                .hosts
                .values()
                .filter(|host| {
                    !host.direct_addresses.is_empty()
                        || host.route_preference != RoutePreference::Auto
                })
                .map(|host| PersistedHostDirectHints {
                    environment_id: host.environment_id.clone(),
                    route_preference: host.route_preference,
                    direct_addresses: host.direct_addresses.clone(),
                })
                .collect(),
        };
        let encoded =
            serde_json::to_string(&payload).map_err(|_| SupervisorError::InvalidInput {
                field: "direct_hints".into(),
                reason: "failed to serialize direct hints payload".into(),
            })?;
        if encoded.len() > MAX_DIRECT_HINTS_JSON_BYTES {
            return Err(SupervisorError::InvalidInput {
                field: "direct_hints".into(),
                reason: format!("serialized payload exceeds {MAX_DIRECT_HINTS_JSON_BYTES} bytes"),
            });
        }
        Ok(encoded)
    }

    /// Atomically validate and import persisted direct address hints into existing catalog entries.
    ///
    /// Two-phase commit: every host record in the payload is validated before any state is mutated.
    /// Unknown hosts in the persisted payload are validated and then ignored without modifying state.
    pub fn import_direct_hints_json(
        &mut self,
        raw_json: &str,
    ) -> Result<Vec<CatalogHostEntry>, SupervisorError> {
        if raw_json.len() > MAX_DIRECT_HINTS_JSON_BYTES {
            return Err(SupervisorError::InvalidInput {
                field: "direct_hints_json".into(),
                reason: format!("exceeds {MAX_DIRECT_HINTS_JSON_BYTES} byte limit"),
            });
        }
        // Do not echo raw serde error details (which can repeat untrusted input values).
        let payload: DirectHintsPersistencePayload =
            serde_json::from_str(raw_json).map_err(|_| SupervisorError::InvalidInput {
                field: "direct_hints_json".into(),
                reason: "malformed direct hints JSON payload".into(),
            })?;
        if payload.schema_version != DIRECT_HINTS_SCHEMA_VERSION {
            return Err(SupervisorError::InvalidInput {
                field: "schema_version".into(),
                reason: format!(
                    "unsupported direct hints version {}",
                    payload.schema_version
                ),
            });
        }
        if payload.hosts.len() > MAX_CATALOG_HOSTS {
            return Err(SupervisorError::InvalidInput {
                field: "hosts".into(),
                reason: format!("exceeds maximum host count of {MAX_CATALOG_HOSTS}"),
            });
        }

        // Phase 1: validate every record before mutating a single catalog entry.
        let mut staged: BTreeMap<String, (RoutePreference, Vec<DirectAddressHint>)> =
            BTreeMap::new();
        for item in payload.hosts {
            let env_id = item.environment_id.trim().to_owned();
            if env_id.is_empty() || env_id.len() > MAX_HOST_IDENT_BYTES {
                return Err(SupervisorError::InvalidInput {
                    field: "environment_id".into(),
                    reason: format!("must be 1..={MAX_HOST_IDENT_BYTES} bytes"),
                });
            }
            let clean_addresses = normalize_direct_addresses(item.direct_addresses)?;
            if self.hosts.contains_key(&env_id) {
                staged.insert(env_id, (item.route_preference, clean_addresses));
            }
        }

        // Phase 2: commit only entries that actually changed, bumping revision once atomically.
        let mut to_apply = Vec::new();
        for (env_id, (pref, addrs)) in staged {
            if let Some(existing) = self.hosts.get(&env_id)
                && (existing.direct_addresses != addrs || existing.route_preference != pref)
            {
                to_apply.push((env_id, pref, addrs));
            }
        }
        if to_apply.is_empty() {
            return Ok(Vec::new());
        }

        self.revision = self.revision.saturating_add(1);
        let rev = self.revision;
        let mut changed = Vec::with_capacity(to_apply.len());
        for (env_id, pref, addrs) in to_apply {
            if let Some(entry) = self.hosts.get_mut(&env_id) {
                entry.route_preference = pref;
                entry.direct_addresses = addrs;
                entry.revision = rev;
                changed.push(entry.clone());
            }
        }
        Ok(changed)
    }

    /// Plans idempotent remote peer subscription frames (`subscribe_providers`,
    /// `subscribe_settings`, `subscribe_artifacts`, `subscribe_memory`, `subscribe_projects`
    /// with `{ machine }`) and stale `unsubscribe` frames for every eligible remote peer currently
    /// held in this catalog.
    pub fn plan_remote_peer_subscriptions(
        &self,
        transport_environment_id: &str,
        capabilities: RemoteSubscriptionCapabilities,
        requested_topics: &[RemoteSubscriptionTopic],
        active_subscriptions: &[ActiveRemoteSubscription],
    ) -> Result<RemoteSubscriptionPlan, SupervisorError> {
        let peers: Vec<RemoteFleetPeerInput> = self
            .hosts
            .values()
            .map(|entry| RemoteFleetPeerInput {
                node_id: entry.environment_id.clone(),
                display_name: entry.display_name.clone(),
                enabled: entry.enabled,
                reachability: entry.reachability,
                is_hub: entry.is_hub,
            })
            .collect();
        plan_remote_peer_subscriptions(
            transport_environment_id,
            &peers,
            capabilities,
            requested_topics,
            active_subscriptions,
        )
    }
}

/// Remote feed subscription topics routed to a Pen-linked peer via `{ machine }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSubscriptionTopic {
    Providers,
    Settings,
    Artifacts,
    Memory,
    Projects,
}

impl RemoteSubscriptionTopic {
    /// All five remote peer subscription topics in deterministic canonical order.
    pub const ALL: [Self; 5] = [
        Self::Providers,
        Self::Settings,
        Self::Artifacts,
        Self::Memory,
        Self::Projects,
    ];

    /// Canonical wire `ClientFrame` `"type"` string.
    pub const fn wire_frame_type(self) -> &'static str {
        match self {
            Self::Providers => "subscribe_providers",
            Self::Settings => "subscribe_settings",
            Self::Artifacts => "subscribe_artifacts",
            Self::Memory => "subscribe_memory",
            Self::Projects => "subscribe_projects",
        }
    }

    const fn short_tag(self) -> &'static str {
        match self {
            Self::Providers => "prov",
            Self::Settings => "set",
            Self::Artifacts => "art",
            Self::Memory => "mem",
            Self::Projects => "proj",
        }
    }
}

/// Host capability flags parsed from `HostFrame::HostStatus` governing whether the connected Hub
/// accepts `{ machine }` on each remote subscription frame without rejecting as `bad_frame`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubscriptionCapabilities {
    #[serde(default)]
    pub remote_settings: bool,
    #[serde(default)]
    pub remote_artifacts: bool,
    #[serde(default)]
    pub remote_memory: bool,
    #[serde(default)]
    pub remote_projects: bool,
}

impl RemoteSubscriptionCapabilities {
    pub const fn all_enabled() -> Self {
        Self {
            remote_settings: true,
            remote_artifacts: true,
            remote_memory: true,
            remote_projects: true,
        }
    }

    pub const fn supports(self, topic: RemoteSubscriptionTopic) -> bool {
        match topic {
            RemoteSubscriptionTopic::Providers | RemoteSubscriptionTopic::Settings => {
                self.remote_settings
            }
            RemoteSubscriptionTopic::Artifacts => self.remote_artifacts,
            RemoteSubscriptionTopic::Memory => self.remote_memory,
            RemoteSubscriptionTopic::Projects => self.remote_projects,
        }
    }

    /// Parses capability flags from a wire `host_status` JSON payload.
    pub fn from_host_status_json(raw_json: &str) -> Result<Self, SupervisorError> {
        if raw_json.len() > MAX_DIRECT_HINTS_JSON_BYTES {
            return Err(SupervisorError::InvalidInput {
                field: "host_status_json".into(),
                reason: format!("exceeds {MAX_DIRECT_HINTS_JSON_BYTES} byte limit"),
            });
        }
        let val: Value =
            serde_json::from_str(raw_json).map_err(|_| SupervisorError::InvalidInput {
                field: "host_status_json".into(),
                reason: "malformed host_status JSON".into(),
            })?;
        let obj = val
            .as_object()
            .ok_or_else(|| SupervisorError::InvalidInput {
                field: "host_status_json".into(),
                reason: "expected JSON object".into(),
            })?;
        let flag = |k: &str| obj.get(k).and_then(Value::as_bool).unwrap_or(false);
        Ok(Self {
            remote_settings: flag("remoteSettings"),
            remote_artifacts: flag("remoteArtifacts"),
            remote_memory: flag("remoteMemory"),
            remote_projects: flag("remoteProjects"),
        })
    }
}

/// One discovered fleet peer evaluated by [`plan_remote_peer_subscriptions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFleetPeerInput {
    pub node_id: String,
    pub display_name: String,
    pub enabled: bool,
    pub reachability: PeerReachability,
    #[serde(default)]
    pub is_hub: bool,
}

/// Already-open remote peer subscription held by the client transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveRemoteSubscription {
    pub node_id: String,
    pub topic: RemoteSubscriptionTopic,
    pub sub_id: String,
}

/// Canonical outbound remote subscription `ClientFrame` ready to transmit over the Hub WebSocket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedRemoteSubscriptionFrame {
    pub node_id: String,
    pub display_name: String,
    pub topic: RemoteSubscriptionTopic,
    pub frame_type: String,
    pub sub_id: String,
    pub wire_json: String,
}

/// Canonical outbound `unsubscribe` `ClientFrame` for a stale remote peer subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedRemoteUnsubscribeFrame {
    pub node_id: String,
    pub topic: RemoteSubscriptionTopic,
    pub sub_id: String,
    pub wire_json: String,
}

/// Reason a peer or `(peer, topic)` pair was omitted from planned subscriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSubscriptionSkipReason {
    SelfMachine,
    Disabled,
    NotReachable,
    CapabilityUnsupported,
    InvalidNodeId,
    ConflatedPenNodeId,
    InvalidDisplayName,
}

/// Diagnostic skip record returned alongside planned frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedRemoteSubscription {
    pub node_id: String,
    pub topic: Option<RemoteSubscriptionTopic>,
    pub reason: RemoteSubscriptionSkipReason,
}

/// Deterministic reconciliation plan for remote fleet peer subscriptions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubscriptionPlan {
    pub subscribe: Vec<PlannedRemoteSubscriptionFrame>,
    pub unsubscribe: Vec<PlannedRemoteUnsubscribeFrame>,
    pub skipped: Vec<SkippedRemoteSubscription>,
}

/// Computes an idempotent, capability-gated plan of canonical `{ machine }` subscription frames
/// (`subscribe_providers`, `subscribe_settings`, `subscribe_artifacts`, `subscribe_memory`,
/// `subscribe_projects`) and stale `unsubscribe` frames for discovered remote fleet peers.
///
/// Guarantees:
/// - Never attaches `{ machine }` for the connected transport host itself (`SelfMachine`).
/// - Rejects 26-char Pen transport IDs (`ConflatedPenNodeId`) and invalid wire IDs.
/// - Gates every topic on its matching `host_status` capability so older hosts never see unknown
///   `machine` fields.
/// - Generates deterministic `subId` values strictly within the 1..=256 byte `client_frame_id` cap.
pub fn plan_remote_peer_subscriptions(
    transport_environment_id: &str,
    peers: &[RemoteFleetPeerInput],
    capabilities: RemoteSubscriptionCapabilities,
    requested_topics: &[RemoteSubscriptionTopic],
    active_subscriptions: &[ActiveRemoteSubscription],
) -> Result<RemoteSubscriptionPlan, SupervisorError> {
    let transport_env =
        HostEnvironmentId::parse(js_trim(transport_environment_id)).map_err(|err| {
            SupervisorError::InvalidInput {
                field: "transport_environment_id".into(),
                reason: err.to_string(),
            }
        })?;
    if peers.len() > MAX_CATALOG_HOSTS {
        return Err(SupervisorError::InvalidInput {
            field: "peers".into(),
            reason: format!("exceeds maximum catalog size of {MAX_CATALOG_HOSTS}"),
        });
    }

    let topics: Vec<RemoteSubscriptionTopic> = if requested_topics.is_empty() {
        RemoteSubscriptionTopic::ALL.to_vec()
    } else {
        let mut seen = BTreeSet::new();
        let mut deduped = Vec::with_capacity(requested_topics.len());
        for &topic in requested_topics {
            if seen.insert(topic) {
                deduped.push(topic);
            }
        }
        deduped
    };

    let mut active_map: BTreeMap<(String, RemoteSubscriptionTopic), String> = BTreeMap::new();
    for active in active_subscriptions {
        let node = js_trim(&active.node_id);
        let sub_id = js_trim(&active.sub_id);
        if !node.is_empty() && !sub_id.is_empty() && sub_id.len() <= 256 {
            active_map.insert((node.to_owned(), active.topic), sub_id.to_owned());
        }
    }

    // Deduplicate peers deterministically by trimmed node_id (last entry wins).
    let mut peer_map: BTreeMap<String, &RemoteFleetPeerInput> = BTreeMap::new();
    for peer in peers {
        peer_map.insert(js_trim(&peer.node_id).to_owned(), peer);
    }

    let mut desired: BTreeSet<(String, RemoteSubscriptionTopic)> = BTreeSet::new();
    let mut plan = RemoteSubscriptionPlan::default();

    for (raw_node_id, peer) in peer_map {
        let skip = |plan: &mut RemoteSubscriptionPlan,
                    node_id: String,
                    topic: Option<RemoteSubscriptionTopic>,
                    reason: RemoteSubscriptionSkipReason| {
            plan.skipped.push(SkippedRemoteSubscription {
                node_id,
                topic,
                reason,
            });
        };
        let node_id = match HostEnvironmentId::parse(&raw_node_id) {
            Ok(valid) => valid.into_string(),
            Err(RoutingError::ConflatedPenNodeId) => {
                skip(
                    &mut plan,
                    raw_node_id,
                    None,
                    RemoteSubscriptionSkipReason::ConflatedPenNodeId,
                );
                continue;
            }
            Err(_) => {
                skip(
                    &mut plan,
                    raw_node_id,
                    None,
                    RemoteSubscriptionSkipReason::InvalidNodeId,
                );
                continue;
            }
        };
        if node_id == transport_env.as_str() {
            skip(
                &mut plan,
                node_id,
                None,
                RemoteSubscriptionSkipReason::SelfMachine,
            );
            continue;
        }
        if !peer.enabled {
            skip(
                &mut plan,
                node_id,
                None,
                RemoteSubscriptionSkipReason::Disabled,
            );
            continue;
        }
        if peer.reachability != PeerReachability::Reachable {
            skip(
                &mut plan,
                node_id,
                None,
                RemoteSubscriptionSkipReason::NotReachable,
            );
            continue;
        }
        let Some(display_name) = clean_wire_machine_name(&peer.display_name, &node_id) else {
            skip(
                &mut plan,
                node_id,
                None,
                RemoteSubscriptionSkipReason::InvalidDisplayName,
            );
            continue;
        };

        for &topic in &topics {
            if !capabilities.supports(topic) {
                skip(
                    &mut plan,
                    node_id.clone(),
                    Some(topic),
                    RemoteSubscriptionSkipReason::CapabilityUnsupported,
                );
                continue;
            }
            let key = (node_id.clone(), topic);
            desired.insert(key.clone());
            if active_map.contains_key(&key) {
                continue;
            }
            let sub_id = canonical_remote_sub_id(topic, &node_id);
            let frame_type = topic.wire_frame_type();
            let wire_json = json!({
                "type": frame_type,
                "subId": sub_id,
                "machine": { "nodeId": node_id, "name": display_name },
            })
            .to_string();
            plan.subscribe.push(PlannedRemoteSubscriptionFrame {
                node_id: node_id.clone(),
                display_name: display_name.clone(),
                topic,
                frame_type: frame_type.to_owned(),
                sub_id,
                wire_json,
            });
        }
    }

    let mut emitted_unsubs: BTreeSet<String> = BTreeSet::new();
    for ((node_id, topic), sub_id) in active_map {
        if !desired.contains(&(node_id.clone(), topic)) && emitted_unsubs.insert(sub_id.clone()) {
            let wire_json = json!({ "type": "unsubscribe", "subId": sub_id }).to_string();
            plan.unsubscribe.push(PlannedRemoteUnsubscribeFrame {
                node_id,
                topic,
                sub_id,
                wire_json,
            });
        }
    }

    Ok(plan)
}

/// Deterministic `subId` bounded strictly to `1..=256` valid ASCII `client_frame_id` bytes.
pub fn canonical_remote_sub_id(topic: RemoteSubscriptionTopic, node_id: &str) -> String {
    let prefix = format!("rsub:{}:", topic.short_tag());
    let candidate = format!("{prefix}{node_id}");
    if candidate.len() <= 256 {
        return candidate;
    }
    let hash = fnv1a_64(node_id.as_bytes());
    let keep = 256usize.saturating_sub(prefix.len() + 17);
    let truncated = &node_id[..keep.min(node_id.len())];
    format!("{prefix}{truncated}-{hash:016x}")
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn clean_wire_machine_name(raw_name: &str, fallback_node_id: &str) -> Option<String> {
    let trimmed = js_trim(raw_name);
    let candidate = if trimmed.is_empty() {
        fallback_node_id
    } else {
        trimmed
    };
    if candidate.is_empty()
        || candidate.encode_utf16().count() > 256
        || candidate.chars().any(char::is_control)
        || candidate.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(candidate.to_owned())
    }
}

fn normalize_host_input(
    input: CatalogHostInput,
    revision: u64,
) -> Result<CatalogHostEntry, SupervisorError> {
    let environment_id = input.environment_id.trim().to_owned();
    if environment_id.is_empty() || environment_id.len() > MAX_HOST_IDENT_BYTES {
        return Err(SupervisorError::InvalidInput {
            field: "environment_id".into(),
            reason: format!("must be 1..={MAX_HOST_IDENT_BYTES} bytes"),
        });
    }
    let display_name = input.display_name.trim().to_owned();
    if display_name.is_empty() || display_name.len() > MAX_HOST_IDENT_BYTES {
        return Err(SupervisorError::InvalidInput {
            field: "display_name".into(),
            reason: format!("must be 1..={MAX_HOST_IDENT_BYTES} bytes"),
        });
    }
    let direct_addresses = normalize_direct_addresses(input.direct_addresses)?;
    let server_version = normalize_server_version(input.server_version)?;

    Ok(CatalogHostEntry {
        environment_id,
        display_name,
        role: input.role,
        connection_kind: input.connection_kind,
        is_hub: input.is_hub,
        enabled: input.enabled,
        reachability: input.reachability,
        server_version,
        drain_state: input.drain_state,
        route_preference: input.route_preference,
        direct_addresses,
        last_seen_ms: input.last_seen_ms,
        revision,
    })
}

fn normalize_server_version(version: Option<String>) -> Result<Option<String>, SupervisorError> {
    let Some(raw) = version else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_SERVER_VERSION_BYTES {
        return Err(SupervisorError::InvalidInput {
            field: "server_version".into(),
            reason: format!("exceeds {MAX_SERVER_VERSION_BYTES} byte limit"),
        });
    }
    Ok(Some(trimmed.to_owned()))
}

fn normalize_direct_addresses(
    hints: Vec<DirectAddressHint>,
) -> Result<Vec<DirectAddressHint>, SupervisorError> {
    if hints.len() > MAX_DIRECT_ADDRESSES_PER_HOST {
        return Err(SupervisorError::InvalidInput {
            field: "direct_addresses".into(),
            reason: format!("exceeds maximum of {MAX_DIRECT_ADDRESSES_PER_HOST} hints per host"),
        });
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(hints.len());
    for hint in hints {
        if hint.port == 0 {
            return Err(SupervisorError::InvalidInput {
                field: "direct_addresses".into(),
                reason: "port must be > 0".into(),
            });
        }
        if !hint.route_kind.is_direct() {
            return Err(SupervisorError::InvalidInput {
                field: "direct_addresses".into(),
                reason: "direct address hint must use a direct route kind (loopback, direct_lan, or tailscale)".into(),
            });
        }
        let addr = normalize_direct_host_or_ip(&hint.address)?;
        let key = (hint.route_kind, addr.clone(), hint.port);
        if seen.insert(key) {
            out.push(DirectAddressHint {
                address: addr,
                port: hint.port,
                route_kind: hint.route_kind,
                observed_at_ms: hint.observed_at_ms,
            });
        }
    }
    out.sort_by(|a, b| {
        a.route_kind
            .rank()
            .cmp(&b.route_kind.rank())
            .then_with(|| a.address.cmp(&b.address))
            .then_with(|| a.port.cmp(&b.port))
    });
    Ok(out)
}

/// Strict allowlist validator accepting only a bare IPv4/IPv6 literal or RFC 1123 hostname.
fn normalize_direct_host_or_ip(raw: &str) -> Result<String, SupervisorError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_DIRECT_ADDRESS_BYTES {
        return Err(SupervisorError::InvalidInput {
            field: "direct_addresses".into(),
            reason: format!("address must be 1..={MAX_DIRECT_ADDRESS_BYTES} bytes"),
        });
    }
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    if is_valid_rfc1123_hostname(trimmed) {
        return Ok(trimmed.to_ascii_lowercase());
    }
    Err(SupervisorError::InvalidInput {
        field: "direct_addresses".into(),
        reason: "direct address must be a valid IP address or RFC 1123 hostname".into(),
    })
}

fn is_valid_rfc1123_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > MAX_DIRECT_ADDRESS_BYTES || host.ends_with('.') {
        return false;
    }
    let mut has_alpha = false;
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if bytes.first() == Some(&b'-') || bytes.last() == Some(&b'-') {
            return false;
        }
        for &b in bytes {
            if b.is_ascii_alphabetic() {
                has_alpha = true;
            } else if !(b.is_ascii_digit() || b == b'-') {
                return false;
            }
        }
    }
    has_alpha
}

fn host_fields_equal(a: &CatalogHostEntry, b: &CatalogHostEntry) -> bool {
    a.environment_id == b.environment_id
        && a.display_name == b.display_name
        && a.role == b.role
        && a.connection_kind == b.connection_kind
        && a.is_hub == b.is_hub
        && a.enabled == b.enabled
        && a.reachability == b.reachability
        && a.server_version == b.server_version
        && a.drain_state == b.drain_state
        && a.route_preference == b.route_preference
        && a.direct_addresses == b.direct_addresses
        && a.last_seen_ms == b.last_seen_ms
}
