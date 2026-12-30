//! Remote fleet peer subscription planner (`Wave 19-R / R-19B`).
//!
//! Computes idempotent, capability- and transport-policy-gated outbound frames for
//! `subscribe_providers`, `subscribe_settings`, `subscribe_artifacts`, `subscribe_memory`, and
//! `subscribe_projects`, plus canonical `unsubscribe` reconciliation for stale or duplicate
//! active subscriptions. Pure Rust, deterministic, zero I/O or clocks.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::indexes::js_trim;
use crate::routing::{HostEnvironmentId, RoutingError};

use super::super::types::{MAX_CATALOG_HOSTS, PeerReachability, SupervisorError};
use super::MAX_DIRECT_HINTS_JSON_BYTES;

/// Maximum number of active remote subscriptions accepted by [`plan_remote_peer_subscriptions`].
pub const MAX_ACTIVE_REMOTE_SUBSCRIPTIONS: usize = MAX_CATALOG_HOSTS * 16;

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

/// Transport policy governing whether the connected WebSocket accepts `{ machine }` peer-forwarded
/// subscriptions (`phone_policy.rs` 1-hop rule vs desktop/Hub-relayed sessions).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSubscriptionTransportMode {
    /// Local UI / desktop / relay-enabled Hub session: `{ machine }` peer subscriptions are
    /// accepted when the Hub advertises the matching `host_status` capability.
    #[default]
    HubRelayed,
    /// Paired phone session obeying `phone_policy.rs` 1-hop rules: `{ machine }` on
    /// `subscribe_{providers,settings,artifacts,memory,projects}` is `LocalUiOnly`, so the planner
    /// refuses `{ machine }` frames (`PhoneOneHopRequired`) and unsubscribes stale ones; phones
    /// subscribe directly on each peer's 1-hop socket via [`plan_direct_peer_subscriptions`].
    PairedPhoneOneHop,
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

/// Canonical outbound remote subscription `ClientFrame` ready to transmit over the WebSocket.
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

/// Canonical outbound `unsubscribe` `ClientFrame` for a stale or duplicate remote subscription.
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
    PhoneOneHopRequired,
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

/// Plans remote peer subscriptions for `HubRelayed` transports (see
/// [`plan_remote_peer_subscriptions_for_transport`] for explicit phone 1-hop gating).
pub fn plan_remote_peer_subscriptions(
    transport_environment_id: &str,
    peers: &[RemoteFleetPeerInput],
    capabilities: RemoteSubscriptionCapabilities,
    requested_topics: &[RemoteSubscriptionTopic],
    active_subscriptions: &[ActiveRemoteSubscription],
) -> Result<RemoteSubscriptionPlan, SupervisorError> {
    plan_remote_peer_subscriptions_for_transport(
        transport_environment_id,
        peers,
        capabilities,
        requested_topics,
        active_subscriptions,
        RemoteSubscriptionTransportMode::HubRelayed,
    )
}

/// Computes an idempotent, capability- and transport-policy-gated plan of canonical `{ machine }`
/// subscription frames (`subscribe_{providers,settings,artifacts,memory,projects}`) and stale or
/// duplicate `unsubscribe` frames for discovered remote fleet peers.
pub fn plan_remote_peer_subscriptions_for_transport(
    transport_environment_id: &str,
    peers: &[RemoteFleetPeerInput],
    capabilities: RemoteSubscriptionCapabilities,
    requested_topics: &[RemoteSubscriptionTopic],
    active_subscriptions: &[ActiveRemoteSubscription],
    transport_mode: RemoteSubscriptionTransportMode,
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
    if active_subscriptions.len() > MAX_ACTIVE_REMOTE_SUBSCRIPTIONS {
        return Err(SupervisorError::InvalidInput {
            field: "active_subscriptions".into(),
            reason: format!("exceeds maximum active limit of {MAX_ACTIVE_REMOTE_SUBSCRIPTIONS}"),
        });
    }

    let topics = dedup_topics(requested_topics);

    let mut active_map: BTreeMap<(String, RemoteSubscriptionTopic), Vec<String>> = BTreeMap::new();
    for active in active_subscriptions {
        let node = js_trim(&active.node_id);
        let sub_id = js_trim(&active.sub_id);
        if !node.is_empty() && !sub_id.is_empty() && sub_id.len() <= 256 {
            let list = active_map
                .entry((node.to_owned(), active.topic))
                .or_default();
            if !list.iter().any(|existing| existing == sub_id) {
                list.push(sub_id.to_owned());
            }
        }
    }

    let mut peer_map: BTreeMap<String, &RemoteFleetPeerInput> = BTreeMap::new();
    for peer in peers {
        peer_map.insert(js_trim(&peer.node_id).to_owned(), peer);
    }

    let mut desired: BTreeSet<(String, RemoteSubscriptionTopic)> = BTreeSet::new();
    let mut plan = RemoteSubscriptionPlan::default();

    for (raw_node_id, peer) in peer_map {
        let mut push_skip = |node_id: String,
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
                push_skip(
                    raw_node_id,
                    None,
                    RemoteSubscriptionSkipReason::ConflatedPenNodeId,
                );
                continue;
            }
            Err(_) => {
                push_skip(
                    raw_node_id,
                    None,
                    RemoteSubscriptionSkipReason::InvalidNodeId,
                );
                continue;
            }
        };
        if node_id == transport_env.as_str() {
            push_skip(node_id, None, RemoteSubscriptionSkipReason::SelfMachine);
            continue;
        }
        if !peer.enabled {
            push_skip(node_id, None, RemoteSubscriptionSkipReason::Disabled);
            continue;
        }
        if peer.reachability != PeerReachability::Reachable {
            push_skip(node_id, None, RemoteSubscriptionSkipReason::NotReachable);
            continue;
        }
        let Some(display_name) = clean_wire_machine_name(&peer.display_name, &node_id) else {
            push_skip(
                node_id,
                None,
                RemoteSubscriptionSkipReason::InvalidDisplayName,
            );
            continue;
        };

        for &topic in &topics {
            if transport_mode == RemoteSubscriptionTransportMode::PairedPhoneOneHop {
                push_skip(
                    node_id.clone(),
                    Some(topic),
                    RemoteSubscriptionSkipReason::PhoneOneHopRequired,
                );
                continue;
            }
            if !capabilities.supports(topic) {
                push_skip(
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
    for ((node_id, topic), sub_ids) in active_map {
        let key = (node_id.clone(), topic);
        let canonical = canonical_remote_sub_id(topic, &node_id);
        let keep_sub = if desired.contains(&key) {
            sub_ids
                .iter()
                .find(|s| *s == &canonical)
                .or_else(|| sub_ids.first())
                .cloned()
        } else {
            None
        };
        for sub_id in sub_ids {
            if keep_sub.as_deref() == Some(sub_id.as_str()) {
                continue;
            }
            if emitted_unsubs.insert(sub_id.clone()) {
                let wire_json = json!({ "type": "unsubscribe", "subId": sub_id }).to_string();
                plan.unsubscribe.push(PlannedRemoteUnsubscribeFrame {
                    node_id: node_id.clone(),
                    topic,
                    sub_id,
                    wire_json,
                });
            }
        }
    }

    Ok(plan)
}

/// Plans direct 1-hop subscription frames (WITHOUT `{ machine }`) for a paired phone connected
/// directly to `peer_node_id`, satisfying `phone_policy.rs` (`orchestration:read` / `memory:read`).
pub fn plan_direct_peer_subscriptions(
    peer_node_id: &str,
    display_name: &str,
    requested_topics: &[RemoteSubscriptionTopic],
) -> Result<Vec<PlannedRemoteSubscriptionFrame>, SupervisorError> {
    let valid_node = HostEnvironmentId::parse(js_trim(peer_node_id)).map_err(|err| {
        SupervisorError::InvalidInput {
            field: "peer_node_id".into(),
            reason: err.to_string(),
        }
    })?;
    let node_id = valid_node.into_string();
    let clean_name = clean_wire_machine_name(display_name, &node_id).ok_or_else(|| {
        SupervisorError::InvalidInput {
            field: "display_name".into(),
            reason: "invalid machine display name".into(),
        }
    })?;
    let mut out = Vec::new();
    for topic in dedup_topics(requested_topics) {
        let sub_id = canonical_remote_sub_id(topic, &node_id);
        let frame_type = topic.wire_frame_type();
        let wire_json = json!({ "type": frame_type, "subId": sub_id }).to_string();
        out.push(PlannedRemoteSubscriptionFrame {
            node_id: node_id.clone(),
            display_name: clean_name.clone(),
            topic,
            frame_type: frame_type.to_owned(),
            sub_id,
            wire_json,
        });
    }
    Ok(out)
}

fn dedup_topics(requested: &[RemoteSubscriptionTopic]) -> Vec<RemoteSubscriptionTopic> {
    if requested.is_empty() {
        return RemoteSubscriptionTopic::ALL.to_vec();
    }
    let mut seen = BTreeSet::new();
    requested
        .iter()
        .copied()
        .filter(|t| seen.insert(*t))
        .collect()
}

/// Deterministic `subId` bounded strictly to `1..=256` valid UTF-8 / `client_frame_id` bytes.
pub fn canonical_remote_sub_id(topic: RemoteSubscriptionTopic, node_id: &str) -> String {
    let prefix = format!("rsub:{}:", topic.short_tag());
    let candidate = format!("{prefix}{node_id}");
    if candidate.len() <= 256 {
        return candidate;
    }
    let hash = fnv1a_64(node_id.as_bytes());
    let mut end = 256usize
        .saturating_sub(prefix.len() + 17)
        .min(node_id.len());
    while end > 0 && !node_id.is_char_boundary(end) {
        end -= 1;
    }
    format!("{prefix}{}-{hash:016x}", &node_id[..end])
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
