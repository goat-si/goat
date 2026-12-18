//! Normalized host & machine catalog with atomic snapshot diffing and direct-hint persistence.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::types::{
    CatalogDiff, CatalogHostEntry, CatalogMachineSummary, DirectAddressHint, DrainState, HostRole,
    MAX_CATALOG_HOSTS, MAX_DIRECT_ADDRESSES_PER_HOST, MachineConnectionKind, PeerReachability,
    RoutePreference, SupervisorError,
};

/// Schema version for persisted non-secret direct address hints.
pub const DIRECT_HINTS_SCHEMA_VERSION: u32 = 1;

/// Maximum serialized JSON payload accepted by [`HostCatalog::import_direct_hints_json`].
pub const MAX_DIRECT_HINTS_JSON_BYTES: usize = 256 * 1024;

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
        let clean_version = server_version
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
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
        serde_json::to_string(&payload).map_err(|err| SupervisorError::InvalidInput {
            field: "direct_hints".into(),
            reason: format!("failed to serialize direct hints: {err}"),
        })
    }

    /// Import persisted direct address hints into existing catalog entries.
    ///
    /// Unknown hosts in the persisted payload are safely ignored. Returns the updated host entries.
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
        let payload: DirectHintsPersistencePayload =
            serde_json::from_str(raw_json).map_err(|err| SupervisorError::InvalidInput {
                field: "direct_hints_json".into(),
                reason: format!("malformed JSON: {err}"),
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

        let mut changed = Vec::new();
        for item in payload.hosts {
            let env_id = item.environment_id.trim();
            if env_id.is_empty() || !self.hosts.contains_key(env_id) {
                continue;
            }
            if let Some(updated) = self.update_direct_addresses(
                env_id,
                item.direct_addresses,
                Some(item.route_preference),
            )? {
                changed.push(updated);
            }
        }
        Ok(changed)
    }
}

fn normalize_host_input(
    input: CatalogHostInput,
    revision: u64,
) -> Result<CatalogHostEntry, SupervisorError> {
    let environment_id = input.environment_id.trim().to_owned();
    if environment_id.is_empty() {
        return Err(SupervisorError::InvalidInput {
            field: "environment_id".into(),
            reason: "must not be empty".into(),
        });
    }
    let display_name = input.display_name.trim().to_owned();
    if display_name.is_empty() {
        return Err(SupervisorError::InvalidInput {
            field: "display_name".into(),
            reason: "must not be empty".into(),
        });
    }
    let direct_addresses = normalize_direct_addresses(input.direct_addresses)?;
    let server_version = input
        .server_version
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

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
        let addr = hint.address.trim().to_owned();
        if addr.is_empty() || hint.port == 0 {
            return Err(SupervisorError::InvalidInput {
                field: "direct_addresses".into(),
                reason: "address must be non-empty and port must be > 0".into(),
            });
        }
        // Reject credential/query/fragment tokens so direct hints remain strictly non-secret.
        if addr.contains('@')
            || addr.contains('?')
            || addr.contains('#')
            || addr.contains('/')
            || addr.chars().any(char::is_whitespace)
        {
            return Err(SupervisorError::InvalidInput {
                field: "direct_addresses".into(),
                reason: "direct address must be a bare host or IP without path, query, or userinfo"
                    .into(),
            });
        }
        if !hint.route_kind.is_direct() {
            return Err(SupervisorError::InvalidInput {
                field: "direct_addresses".into(),
                reason: "direct address hint must use a direct route kind (loopback, direct_lan, or tailscale)".into(),
            });
        }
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
