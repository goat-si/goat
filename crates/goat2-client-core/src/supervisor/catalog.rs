//! Normalized host & machine catalog with atomic snapshot diffing and direct-hint persistence.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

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
        self.plan_remote_peer_subscriptions_for_transport(
            transport_environment_id,
            capabilities,
            requested_topics,
            active_subscriptions,
            RemoteSubscriptionTransportMode::HubRelayed,
        )
    }

    /// Plans remote peer subscriptions for an explicit [`RemoteSubscriptionTransportMode`]
    /// (`HubRelayed` vs `PairedPhoneOneHop`).
    pub fn plan_remote_peer_subscriptions_for_transport(
        &self,
        transport_environment_id: &str,
        capabilities: RemoteSubscriptionCapabilities,
        requested_topics: &[RemoteSubscriptionTopic],
        active_subscriptions: &[ActiveRemoteSubscription],
        transport_mode: RemoteSubscriptionTransportMode,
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
        plan_remote_peer_subscriptions_for_transport(
            transport_environment_id,
            &peers,
            capabilities,
            requested_topics,
            active_subscriptions,
            transport_mode,
        )
    }
}

mod remote_subs;
pub use remote_subs::*;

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
