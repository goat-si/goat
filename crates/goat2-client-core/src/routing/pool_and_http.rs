//! Canonical Pool Hub `expectedPoolOwner`, Pen HTTP `?machine=` target routing, and
//! direct-only safe Pen relay resolution.
//!
//! Fixes `P0-02`, `P0-03`, `P1-01`, and `P1-02`.

use super::id_space::{HostEnvironmentId, PairedHostRecord, RoutingError};
use crate::indexes::{encode_uri_component, js_trim};
use serde::{Deserialize, Serialize};

/// Applied Pool owner view reported by `HostStatus.poolOwner` alongside `hub_managed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolOwnerView {
    /// Contract version (must be `1`).
    pub v: u32,
    pub cluster_id: String,
    /// Host `environmentId` / `thisMachine.nodeId` of the Pool Hub (NEVER a Pen node ID).
    pub node_id: String,
    pub generation: u64,
    pub roster_revision: u64,
    /// `"ready"`, `"preparing"`, `"unavailable"`, etc.
    pub phase: String,
    /// Whether the connected host/cluster is hub-managed (`host.hub_managed()`).
    pub hub_managed: bool,
    /// Optional bot IDs present in `poolOwner.roster` values. When non-empty and `bot_id` is
    /// provided to [`resolve_expected_pool_owner_for_bot`], membership is checked too.
    #[serde(default)]
    pub roster_bot_ids: Vec<String>,
}

/// Wire `ExpectedPoolOwner` tuple (`crates/goat2-contracts/src/subscribe/command_types.rs`).
///
/// Note that on the wire `generation` and `rosterRevision` serialize as decimal strings
/// (`"1"`, `"4"`, ...) matching `^[1-9][0-9]{0,19}$`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectedPoolOwnerRef {
    pub cluster_id: String,
    pub node_id: String,
    pub generation: u64,
    pub roster_revision: u64,
}

impl ExpectedPoolOwnerRef {
    /// Serialize into the exact wire JSON shape expected by `ClientFrame::SendInput` /
    /// `ClientFrame::UpdateBot` (`generation` and `rosterRevision` as decimal strings).
    pub fn to_wire_json(&self) -> serde_json::Value {
        serde_json::json!({
            "clusterId": self.cluster_id,
            "nodeId": self.node_id,
            "generation": self.generation.to_string(),
            "rosterRevision": self.roster_revision.to_string(),
        })
    }
}

/// Resolve `expectedPoolOwner` for a `send_input` targeting `target_env_id` on a thread of
/// `thread_kind` (`"bot"`, `"user"`, `"worker"`).
///
/// Fixes `P0-02` & `P0-03`:
/// - Uses host `environmentId` (`HostEnvironmentId`), rejecting any conflated Pen transport ID.
/// - Attaches `expectedPoolOwner` for **BOTH direct-Hub AND relayed-Hub** `"bot"` threads,
///   including normal Thread Detail / Inbox / Search sends — never strips it on direct Hub sends!
/// - Returns `Ok(None)` for non-hub-managed hosts or non-bot threads (`"user"`, `"worker"`),
///   matching `crates/goat2-host-core/src/core/commands/send_owner.rs:41-77`.
pub fn resolve_expected_pool_owner(
    target_env_id: &str,
    thread_kind: &str,
    pool_owner: Option<&PoolOwnerView>,
) -> Result<Option<ExpectedPoolOwnerRef>, RoutingError> {
    resolve_expected_pool_owner_for_bot(target_env_id, thread_kind, None, pool_owner)
}

/// Same as [`resolve_expected_pool_owner`], additionally verifying `bot_id` membership in
/// `pool_owner.roster_bot_ids` when both are provided.
pub fn resolve_expected_pool_owner_for_bot(
    target_env_id: &str,
    thread_kind: &str,
    bot_id: Option<&str>,
    pool_owner: Option<&PoolOwnerView>,
) -> Result<Option<ExpectedPoolOwnerRef>, RoutingError> {
    let target = HostEnvironmentId::parse(js_trim(target_env_id))?;
    let kind = js_trim(thread_kind);

    if kind != "bot" {
        return Ok(None);
    }

    let Some(owner) = pool_owner else {
        return Ok(None);
    };
    if !owner.hub_managed {
        return Ok(None);
    }

    let owner_node = HostEnvironmentId::parse(js_trim(&owner.node_id))?;
    let cluster_id = HostEnvironmentId::parse(js_trim(&owner.cluster_id)).map_err(|_| {
        RoutingError::InvalidPoolOwner {
            reason: "invalid clusterId".into(),
        }
    })?;

    if owner.v != 1 {
        return Err(RoutingError::InvalidPoolOwner {
            reason: format!("unsupported pool owner version {}", owner.v),
        });
    }
    if owner.generation == 0 || owner.roster_revision == 0 {
        return Err(RoutingError::InvalidPoolOwner {
            reason: "generation and rosterRevision must be >= 1".into(),
        });
    }

    if owner_node.as_str() != target.as_str() {
        // Target host is not the Pool Hub owning these bots.
        return Ok(None);
    }

    let phase = js_trim(&owner.phase);
    if phase != "ready" {
        return Err(RoutingError::PoolOwnerNotReady {
            phase: phase.to_owned(),
        });
    }

    if let Some(bid) = bot_id.map(js_trim).filter(|s| !s.is_empty())
        && !owner.roster_bot_ids.is_empty()
        && !owner.roster_bot_ids.iter().any(|entry| entry == bid)
    {
        return Err(RoutingError::InvalidPoolOwner {
            reason: format!("bot '{bid}' is not in active poolOwner roster"),
        });
    }

    Ok(Some(ExpectedPoolOwnerRef {
        cluster_id: cluster_id.into_string(),
        node_id: owner_node.into_string(),
        generation: owner.generation,
        roster_revision: owner.roster_revision,
    }))
}

/// Resolved Pen HTTP dial target and path (`P1-01`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PenHttpTarget {
    /// Host `environmentId` whose Pen transport socket should be dialed (either `target_env_id`
    /// directly or `fleet_hub` when relaying via `?machine=`).
    pub transport_env_id: String,
    /// Route path with `?machine=<encodeURIComponent(target_env_id)>` appended when relayed.
    pub resolved_path: String,
    /// Present when relayed through `fleet_hub`; `None` when dialed directly to `target_env_id`.
    pub machine_query_node_id: Option<String>,
    /// `true` iff traffic is relayed through `fleet_hub` using `?machine=`.
    pub is_relayed: bool,
}

/// Returns `true` iff `route_path` (path part without query/fragment) supports 1-hop `?machine=`
/// fleet proxying on the GOAT 2 phone router (`bot_avatar_http.rs`, `media_gen_http.rs`,
/// `media_gen_library_http.rs`).
///
/// Strictly excludes `/api/connectors/*` (`403 phone_single_hop_only` on phone_router) and the
/// non-proxyable `/api/media-gen/*` mutation routes (`providers/*`, `edit-image`, `generate-video`,
/// `save-output`, `library/{id}`, `inputs`) which ignore `?machine=` and would otherwise mutate
/// the Hub host instead of the target peer.
pub fn route_supports_machine_proxy(route_path: &str) -> bool {
    let path_only = route_path
        .split(['?', '#'])
        .next()
        .unwrap_or(route_path);
    let segs: Vec<&str> = path_only.split('/').filter(|s| !s.is_empty()).collect();
    matches!(
        segs.as_slice(),
        ["api", "bots", "avatars"]
            | ["api", "bots", "avatars", _]
            | ["api", "media-gen", "capabilities"]
            | ["api", "media-gen", "generate-image"]
            | ["api", "media-gen", "library"]
            | ["api", "media-gen", "file", _]
    )
}

fn append_machine_query(route_path: &str, target_env_id: &str) -> String {
    let (before_frag, frag) = match route_path.find('#') {
        Some(idx) => (&route_path[..idx], Some(&route_path[idx..])),
        None => (route_path, None),
    };
    let encoded_machine = encode_uri_component(target_env_id);
    let updated = match before_frag.find('?') {
        None => format!("{before_frag}?machine={encoded_machine}"),
        Some(q_idx) => {
            let path = &before_frag[..q_idx];
            let query = &before_frag[q_idx + 1..];
            let mut kept: Vec<&str> = query
                .split('&')
                .filter(|pair| {
                    !pair.is_empty()
                        && pair.split('=').next().unwrap_or_default() != "machine"
                })
                .collect();
            let machine_kv = format!("machine={encoded_machine}");
            if kept.is_empty() {
                format!("{path}?{machine_kv}")
            } else {
                kept.push(&machine_kv);
                format!("{path}?{}", kept.join("&"))
            }
        }
    };
    match frag {
        Some(f) => format!("{updated}{f}"),
        None => updated,
    }
}

/// Resolve `(transport_env_id, resolved_path)` for a Pen HTTP call to `target_env_id`.
///
/// Fixes `P1-01`:
/// - Direct hit: if `target_env_id` is in `paired_hosts`, dials `target_env_id` directly with
///   `route_path` unchanged.
/// - Fleet relay: if `target_env_id` is not directly paired and `fleet_hub` is available, dials
///   `fleet_hub` and appends `?machine=<encodeURIComponent(target_env_id)>` (or `&machine=...`)
///   for supported proxyable routes (bot avatars, media-gen, connectors).
/// - Rejects conflated Pen transport node IDs on both `target_env_id` and `fleet_hub`.
pub fn resolve_pen_http_target(
    target_env_id: &str,
    route_path: &str,
    paired_hosts: &[PairedHostRecord],
    fleet_hub: Option<&str>,
) -> Result<PenHttpTarget, RoutingError> {
    let target = HostEnvironmentId::parse(js_trim(target_env_id))?;
    if !route_path.starts_with('/')
        || route_path.contains("://")
        || route_path.chars().any(char::is_control)
    {
        return Err(RoutingError::InvalidRoutePath);
    }

    let is_directly_paired = paired_hosts
        .iter()
        .any(|host| js_trim(&host.environment_id) == target.as_str());
    if is_directly_paired {
        return Ok(PenHttpTarget {
            transport_env_id: target.into_string(),
            resolved_path: route_path.to_owned(),
            machine_query_node_id: None,
            is_relayed: false,
        });
    }

    let Some(raw_hub) = fleet_hub.map(js_trim).filter(|s| !s.is_empty()) else {
        return Err(RoutingError::NoReachableTransport);
    };
    let hub = HostEnvironmentId::parse(raw_hub)?;

    if hub.as_str() == target.as_str() {
        return Ok(PenHttpTarget {
            transport_env_id: hub.into_string(),
            resolved_path: route_path.to_owned(),
            machine_query_node_id: None,
            is_relayed: false,
        });
    }

    if !route_supports_machine_proxy(route_path) {
        return Err(RoutingError::RouteNotProxyable);
    }

    let resolved_path = append_machine_query(route_path, target.as_str());
    Ok(PenHttpTarget {
        transport_env_id: hub.into_string(),
        resolved_path,
        machine_query_node_id: Some(target.into_string()),
        is_relayed: true,
    })
}

/// Resolve the effective Pen relay list for a host dial (`P1-02`).
///
/// Rules (matching `crates/goat2-mobile-transport/src/pen/wire.rs:715-727` &
/// `crates/goat2-client-ffi/src/pen_http_media_ffi/requests.rs:167-169`):
/// 1. If `relays` has any non-blank entries, return those trimmed entries.
/// 2. If `relays` is empty AND `direct_endpoints` has any non-blank entries (LAN / Tailscale
///    direct-only pairing), return `[]` — NEVER inject `default_relays`!
/// 3. Only when BOTH `relays` and `direct_endpoints` are empty, fall back to `default_relays`.
pub fn resolve_pen_relays(
    relays: &[String],
    direct_endpoints: &[String],
    default_relays: &[String],
) -> Vec<String> {
    let clean = |items: &[String]| -> Vec<String> {
        items
            .iter()
            .map(|s| js_trim(s))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };

    let explicit_relays = clean(relays);
    if !explicit_relays.is_empty() {
        return explicit_relays;
    }

    let has_direct = direct_endpoints.iter().any(|s| !js_trim(s).is_empty());
    if has_direct {
        return Vec::new();
    }

    clean(default_relays)
}
