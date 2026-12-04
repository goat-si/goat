//! Remote update-storm prevention invariants (learned from GOAT 1 Nightly 419->425; compared with
//! GOAT 1 `packages/v1/client-runtime/src/connection/outdatedHostUpdate.ts`).
//!
//! Status: core guard library & unit-tested coordinator primitives (not yet wired into remote
//! SSH/Pen runtime-prep RPC handlers; `update --stage-only` is wired into the `goat2-host` CLI).
//!
//! Enforces four hard invariants when coordinating updates across remote fleet machines:
//!
//! 1. **Canonical machine-identity deduplication across aliases**: resolves registered strong
//!    aliases (`device_id`, `pen-<nodeId>`, raw `<nodeId>`, Tailscale MagicDNS/FQDN/IP, SSH
//!    aliases) and unambiguous weak display-name aliases (`pen-<name>`, `<name>`) to a single
//!    [CanonicalMachineKey]. Refuses to silently merge two distinct known `device_id`s, refuses
//!    unregistered targets (`IdentityError::UnknownTarget`), and refuses merging two keys that
//!    both have active in-flight operations. Concurrent requests for the same version arriving via
//!    different aliases coalesce onto the single in-flight operation.
//! 2. **Non-blocking reads, status queries, and session issuance**: internal state uses a
//!    short-held `std::sync::Mutex` that is NEVER held across `.await`, so `status()`,
//!    `snapshot()`, `is_updating()`, and `issue_session_permit()` always complete immediately
//!    even while remote transfers or restarts are in flight.
//! 3. **Bounded host-push concurrency with parallel remote self-downloads**:
//!    [TransferMode::HostPush] acquires an owned permit from a bounded semaphore (default 2,
//!    RAII-released on completion, failure, cancellation, or panic), while
//!    [TransferMode::RemoteSelfDownload] bypasses the host-push semaphore so distinct machines
//!    download releases from the release server in parallel.
//! 4. **Two-phase pre-staging before restart**: [RemoteUpdateCoordinator::pre_stage] transfers,
//!    verifies, and stages the release into `UpdatePhase::PreStaged` without restarting the
//!    running remote host; [RemoteUpdateCoordinator::apply_staged_restart] later validates the
//!    matching staged artifact and runs the restart hook without re-transferring.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::future::Future;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::MeshBinding;
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, watch};

/// Default maximum number of concurrent host-push transfers uploading from this host.
pub const DEFAULT_HOST_PUSH_CONCURRENCY: usize = 2;

/// Canonical identity of a physical remote machine used to deduplicate update operations.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CanonicalMachineKey(String);

impl CanonicalMachineKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for CanonicalMachineKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CanonicalMachineKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Known identifiers and network aliases for a remote machine.
#[derive(Debug, Clone, Default)]
pub struct MachineIdentityInput {
    pub device_id: Option<String>,
    pub pen_node_id: Option<String>,
    pub name: Option<String>,
    pub tailscale_fqdn: Option<String>,
    pub ips: Vec<String>,
    pub ssh_aliases: Vec<String>,
}

/// Errors returned while registering or resolving canonical machine identity.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentityError {
    #[error("empty machine identifier or alias")]
    EmptyIdentifier,
    #[error(
        "alias '{alias}' conflicts between device '{existing_device}' and '{requested_device}'"
    )]
    ConflictingDeviceId {
        alias: String,
        existing_device: String,
        requested_device: String,
    },
    #[error(
        "cannot merge machine '{merging}' into '{existing}' while both have in-flight operations"
    )]
    MergeWhileInFlight { existing: String, merging: String },
    #[error("unknown machine target '{target}'")]
    UnknownTarget { target: String },
}

/// Summary of a batch identity import (continues past individual conflicts instead of aborting).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    pub skipped_conflicts: Vec<(String, IdentityError)>,
}

/// Normalizes a machine alias (trims whitespace, lowercases ASCII, strips trailing DNS dots and
/// surrounding IPv6 brackets). Returns `None` when empty.
pub fn normalize_alias(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn push_pen_variants(out: &mut BTreeSet<String>, raw: &str) {
    let Some(norm) = normalize_alias(raw) else {
        return;
    };
    if let Some(stripped) = norm.strip_prefix("pen-") {
        if !stripped.is_empty() {
            out.insert(stripped.to_owned());
            out.insert(norm);
        }
    } else {
        out.insert(format!("pen-{norm}"));
        out.insert(norm);
    }
}

fn collect_input_aliases(
    input: &MachineIdentityInput,
) -> (Option<String>, BTreeSet<String>, BTreeSet<String>) {
    let mut strong_aliases = BTreeSet::new();
    let mut weak_name_aliases = BTreeSet::new();
    let canonical_device = input
        .device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(ref dev) = canonical_device
        && let Some(norm) = normalize_alias(dev)
    {
        strong_aliases.insert(norm);
    }
    if let Some(ref node_id) = input.pen_node_id {
        push_pen_variants(&mut strong_aliases, node_id);
    }
    if let Some(ref name) = input.name {
        // Display names are weak aliases: they never trigger a merge or conflict between machines.
        push_pen_variants(&mut weak_name_aliases, name);
    }
    if let Some(ref fqdn) = input.tailscale_fqdn
        && let Some(norm) = normalize_alias(fqdn)
    {
        strong_aliases.insert(norm.clone());
        if let Some((short, _)) = norm.split_once('.')
            && !short.is_empty()
            && norm.ends_with(".ts.net")
        {
            push_pen_variants(&mut strong_aliases, short);
        }
    }
    for ip in &input.ips {
        if let Some(norm) = normalize_alias(ip) {
            strong_aliases.insert(norm);
        }
    }
    for ssh in &input.ssh_aliases {
        if let Some(norm) = normalize_alias(ssh) {
            if let Some(stripped) = norm.strip_prefix("pen-")
                && !stripped.is_empty()
            {
                strong_aliases.insert(stripped.to_owned());
            }
            strong_aliases.insert(norm);
        }
    }
    (canonical_device, strong_aliases, weak_name_aliases)
}

/// Registry mapping all aliases of a physical machine (`pen-<name>`, `pen-<nodeId>`, raw
/// `<nodeId>`, Tailscale MagicDNS/FQDN/IP, SSH aliases, and canonical `device_id`) to one
/// [CanonicalMachineKey]. Never silently merges two distinct known `device_id`s.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct MachineIdentityRegistry {
    alias_to_key: HashMap<String, CanonicalMachineKey>,
    key_to_device: HashMap<CanonicalMachineKey, String>,
    key_aliases: HashMap<CanonicalMachineKey, BTreeSet<String>>,
}

impl MachineIdentityRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a machine and its aliases, returning its canonical key (and any previous
    /// alias-only keys that were merged/upgraded into it). Refuses any merge that would combine
    /// two distinct known `device_id`s.
    pub fn register(
        &mut self,
        input: MachineIdentityInput,
    ) -> Result<CanonicalMachineKey, IdentityError> {
        self.register_with_migrations(input, |_| false)
            .map(|(key, _)| key)
    }

    fn register_with_migrations(
        &mut self,
        input: MachineIdentityInput,
        is_in_flight: impl Fn(&CanonicalMachineKey) -> bool,
    ) -> Result<(CanonicalMachineKey, Vec<CanonicalMachineKey>), IdentityError> {
        let (canonical_device, strong_aliases, weak_name_aliases) = collect_input_aliases(&input);
        if strong_aliases.is_empty() && weak_name_aliases.is_empty() {
            return Err(IdentityError::EmptyIdentifier);
        }

        // Only strong identity aliases match/merge existing canonical keys; display names never
        // merge two distinct machines (nor conflict when two hosts share a display name).
        let mut matched_keys: BTreeSet<CanonicalMachineKey> = BTreeSet::new();
        let mut alias_hit: HashMap<CanonicalMachineKey, String> = HashMap::new();
        for alias in &strong_aliases {
            if let Some(existing_key) = self.alias_to_key.get(alias) {
                matched_keys.insert(existing_key.clone());
                alias_hit
                    .entry(existing_key.clone())
                    .or_insert_with(|| alias.clone());
            }
        }

        // Conflict check BEFORE any mutation: refuse merging two distinct known device IDs!
        let mut known_device: Option<(String, String)> = None;
        for key in &matched_keys {
            if let Some(existing_dev) = self.key_to_device.get(key) {
                let hit = alias_hit.get(key).cloned().unwrap_or_else(|| key.0.clone());
                if let Some((ref first_dev, _)) = known_device {
                    if first_dev != existing_dev {
                        return Err(IdentityError::ConflictingDeviceId {
                            alias: hit,
                            existing_device: first_dev.clone(),
                            requested_device: existing_dev.clone(),
                        });
                    }
                } else {
                    known_device = Some((existing_dev.clone(), hit));
                }
            }
        }
        if let Some(ref req_dev) = canonical_device
            && let Some((ref existing_dev, ref hit)) = known_device
            && existing_dev != req_dev
        {
            return Err(IdentityError::ConflictingDeviceId {
                alias: hit.clone(),
                existing_device: existing_dev.clone(),
                requested_device: req_dev.clone(),
            });
        }

        // Choose the winning canonical key:
        // 1. Known device_id (either newly provided or already bound on a matched key).
        // 2. Existing matched key (deterministic smallest).
        // 3. Highest-priority normalized identifier from the input.
        let resolved_device = canonical_device.or_else(|| known_device.map(|(d, _)| d));
        let winner = if let Some(ref dev) = resolved_device {
            CanonicalMachineKey(dev.clone())
        } else if let Some(first) = matched_keys.iter().next() {
            first.clone()
        } else {
            let primary = input
                .pen_node_id
                .as_deref()
                .and_then(normalize_alias)
                .map(|s| s.strip_prefix("pen-").unwrap_or(&s).to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| input.tailscale_fqdn.as_deref().and_then(normalize_alias))
                .or_else(|| input.ssh_aliases.iter().find_map(|a| normalize_alias(a)))
                .or_else(|| input.ips.iter().find_map(|a| normalize_alias(a)))
                .or_else(|| {
                    input.name.as_deref().and_then(normalize_alias).map(|s| {
                        if self.alias_to_key.contains_key(&s) {
                            format!("name-{}", uuid::Uuid::new_v4().simple())
                        } else {
                            s
                        }
                    })
                })
                .unwrap_or_else(|| {
                    strong_aliases
                        .iter()
                        .chain(weak_name_aliases.iter())
                        .next()
                        .expect("non-empty")
                        .clone()
                });
            CanonicalMachineKey(primary)
        };

        // Refuse merging keys if more than one participating key currently has an active in-flight
        // operation (prevents clobbering or orphaning an active single-flight slot).
        let mut active_in_flight_keys: Vec<CanonicalMachineKey> = matched_keys
            .iter()
            .filter(|k| is_in_flight(k))
            .cloned()
            .collect();
        if is_in_flight(&winner) && !active_in_flight_keys.contains(&winner) {
            active_in_flight_keys.push(winner.clone());
        }
        if active_in_flight_keys.len() > 1 {
            return Err(IdentityError::MergeWhileInFlight {
                existing: active_in_flight_keys[0].0.clone(),
                merging: active_in_flight_keys[1].0.clone(),
            });
        }

        // Merge any matched keys into `winner` and remap their aliases.
        let mut migrated = Vec::new();
        let mut merged_aliases = strong_aliases;
        // Attach weak display-name aliases ONLY when unoccupied (or already bound to `winner`).
        for alias in weak_name_aliases {
            match self.alias_to_key.get(&alias) {
                None => {
                    merged_aliases.insert(alias);
                }
                Some(owner) if *owner == winner || matched_keys.contains(owner) => {
                    merged_aliases.insert(alias);
                }
                Some(_) => {}
            }
        }
        for old_key in matched_keys {
            if old_key != winner {
                migrated.push(old_key.clone());
                self.key_to_device.remove(&old_key);
                if let Some(old_set) = self.key_aliases.remove(&old_key) {
                    merged_aliases.extend(old_set);
                }
            }
        }
        if let Some(existing_set) = self.key_aliases.get(&winner) {
            merged_aliases.extend(existing_set.iter().cloned());
        }

        for alias in &merged_aliases {
            self.alias_to_key.insert(alias.clone(), winner.clone());
        }
        self.key_aliases.insert(winner.clone(), merged_aliases);
        if let Some(dev) = resolved_device {
            self.key_to_device.insert(winner.clone(), dev);
        }

        Ok((winner, migrated))
    }

    /// Registers a single [MeshBinding] (`device_id` + `pen_node_id`).
    pub fn register_mesh_binding(
        &mut self,
        binding: &MeshBinding,
    ) -> Result<CanonicalMachineKey, IdentityError> {
        self.register(MachineIdentityInput {
            device_id: Some(binding.device_id.clone()),
            pen_node_id: Some(binding.pen_node_id.clone()),
            ..Default::default()
        })
    }

    /// Imports all [MeshBinding] records into the registry, skipping and reporting conflicts
    /// instead of aborting the batch.
    pub fn import_mesh_bindings(&mut self, bindings: &[MeshBinding]) -> ImportReport {
        let mut report = ImportReport::default();
        for b in bindings {
            match self.register_mesh_binding(b) {
                Ok(_) => report.imported += 1,
                Err(err) => report.skipped_conflicts.push((b.device_id.clone(), err)),
            }
        }
        report
    }

    /// Imports bound Pen members as returned by `PenLinks::bound_members()`
    /// (`(pen_node_id, device_id, name)`), skipping and reporting conflicts instead of aborting.
    pub fn import_pen_members(&mut self, members: &[(String, String, String)]) -> ImportReport {
        let mut report = ImportReport::default();
        for (pen_node_id, device_id, name) in members {
            match self.register(MachineIdentityInput {
                device_id: Some(device_id.clone()),
                pen_node_id: Some(pen_node_id.clone()),
                name: (!name.trim().is_empty()).then(|| name.clone()),
                ..Default::default()
            }) {
                Ok(_) => report.imported += 1,
                Err(err) => report.skipped_conflicts.push((device_id.clone(), err)),
            }
        }
        report
    }

    /// Imports bindings for the given Pen node IDs from a `pen_links::Bindings` table.
    pub fn import_from_pen_bindings(
        &mut self,
        bindings: &crate::pen_links::Bindings,
        pen_node_ids: &[&str],
    ) -> Result<usize, IdentityError> {
        let mut count = 0;
        for &node_id in pen_node_ids {
            let bare = node_id
                .trim()
                .strip_prefix("pen-")
                .unwrap_or(node_id.trim());
            if let Some(device_id) = bindings.device_of(bare) {
                self.register(MachineIdentityInput {
                    device_id: Some(device_id),
                    pen_node_id: Some(bare.to_owned()),
                    ..Default::default()
                })?;
                count += 1;
            }
        }
        Ok(count)
    }

    /// Resolves any alias (`pen-<name>`, `pen-<nodeId>`, `<nodeId>`, MagicDNS FQDN, IP, SSH alias,
    /// or `device_id`) to its registered [CanonicalMachineKey].
    pub fn resolve(&self, target: &str) -> Option<CanonicalMachineKey> {
        let norm = normalize_alias(target)?;
        if let Some(key) = self.alias_to_key.get(&norm) {
            return Some(key.clone());
        }
        if let Some(stripped) = norm.strip_prefix("pen-")
            && let Some(key) = self.alias_to_key.get(stripped)
        {
            return Some(key.clone());
        }
        if norm.ends_with(".ts.net")
            && let Some((short, _)) = norm.split_once('.')
            && let Some(key) = self.alias_to_key.get(short)
        {
            return Some(key.clone());
        }
        None
    }

    /// Resolves `target` via this registry first, falling back to `pen_links::Bindings` (supporting
    /// `device_id`, raw `<nodeId>`, and `pen-<nodeId>`).
    pub fn resolve_with_bindings(
        &self,
        target: &str,
        bindings: &crate::pen_links::Bindings,
    ) -> Option<CanonicalMachineKey> {
        if let Some(key) = self.resolve(target) {
            return Some(key);
        }
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return None;
        }
        if bindings.node_of(trimmed).is_some() {
            return Some(CanonicalMachineKey(trimmed.to_owned()));
        }
        let bare = trimmed
            .strip_prefix("pen-")
            .or_else(|| trimmed.strip_prefix("PEN-"))
            .unwrap_or(trimmed);
        bindings.device_of(bare).map(CanonicalMachineKey)
    }

    /// Resolves `target` to a registered [CanonicalMachineKey], or normalizes it into a canonical
    /// ad-hoc key if unregistered.
    pub fn resolve_or_canonicalize(
        &self,
        target: &str,
    ) -> Result<CanonicalMachineKey, IdentityError> {
        if let Some(key) = self.resolve(target) {
            return Ok(key);
        }
        let norm = normalize_alias(target).ok_or(IdentityError::EmptyIdentifier)?;
        let bare = norm.strip_prefix("pen-").unwrap_or(&norm);
        if bare.is_empty() {
            return Err(IdentityError::EmptyIdentifier);
        }
        Ok(CanonicalMachineKey(bare.to_owned()))
    }

    /// Known canonical `device_id` for a key, if bound.
    pub fn device_id_of(&self, key: &CanonicalMachineKey) -> Option<&str> {
        self.key_to_device.get(key).map(String::as_str)
    }

    /// All normalized aliases currently associated with `key`.
    pub fn aliases_of(&self, key: &CanonicalMachineKey) -> Vec<String> {
        self.key_aliases
            .get(key)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default()
    }
}

/// How an update artifact is transferred to the remote machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    /// Local host uploads/pushes the archive over SSH/Pen: subject to bounded concurrency cap.
    HostPush,
    /// Remote host downloads directly from CDN/release server: runs in parallel across machines.
    RemoteSelfDownload,
}

/// Verified pre-staged artifact on a remote machine ready for a subsequent restart step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedArtifact {
    pub version: String,
    pub staged_path: PathBuf,
    pub checksum_sha256: String,
}

impl StagedArtifact {
    pub fn validate(&self, expected_version: &str) -> Result<(), String> {
        if self.version.trim().is_empty() || self.version != expected_version {
            return Err(format!(
                "staged artifact version '{}' does not match requested '{}'",
                self.version, expected_version
            ));
        }
        if self.staged_path.as_os_str().is_empty() {
            return Err("staged artifact path must not be empty".into());
        }
        if self.checksum_sha256.len() != 64
            || !self.checksum_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("staged artifact checksum must be 64 hex characters".into());
        }
        Ok(())
    }
}

/// Lifecycle phase of a remote machine's update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UpdatePhase {
    Idle,
    Queued {
        version: String,
        transfer_mode: TransferMode,
    },
    Transferring {
        version: String,
        transfer_mode: TransferMode,
    },
    PreStaged {
        version: String,
        staged_path: PathBuf,
        checksum_sha256: String,
    },
    Restarting {
        version: String,
        staged_path: PathBuf,
    },
    RollingBack {
        target_version: Option<String>,
        reason: String,
    },
    RolledBack {
        restored_version: Option<String>,
        failed_version: Option<String>,
        reason: String,
    },
    Applied {
        version: String,
    },
    Failed {
        version: String,
        reason: String,
    },
}

/// Recorded pre-update state captured for atomic rollback on failure or explicit rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_staged: Option<StagedArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolled_back_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Snapshot of a single canonical remote machine's update state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteUpdateStatus {
    pub machine: CanonicalMachineKey,
    pub phase: UpdatePhase,
    pub staged: Option<StagedArtifact>,
    pub active_version: Option<String>,
    pub coalesced_requests: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_rollback: Option<RollbackSnapshot>,
}

impl RemoteUpdateStatus {
    fn idle(machine: CanonicalMachineKey) -> Self {
        Self {
            machine,
            phase: UpdatePhase::Idle,
            staged: None,
            active_version: None,
            coalesced_requests: 0,
            previous_version: None,
            last_rollback: None,
        }
    }
}

/// Operation class checked by [authorize_remote_update].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteUpdateAction {
    ReadStatus,
    RegisterTarget,
    PreStage,
    ApplyStagedRestart,
    Rollback,
}

impl RemoteUpdateAction {
    pub fn is_mutating(self) -> bool {
        !matches!(self, Self::ReadStatus)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadStatus => "status",
            Self::RegisterTarget => "register_target",
            Self::PreStage => "pre_stage",
            Self::ApplyStagedRestart => "apply_staged_restart",
            Self::Rollback => "rollback",
        }
    }
}

/// Authenticated caller role evaluated fail-closed before any remote-update operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteUpdateRole {
    /// Local host owner authenticated with the host UI bearer token.
    HostOwner,
    /// Authenticated mesh peer proved by Pen member identity.
    MeshPeer {
        node_id: String,
        has_remote_update_capability: bool,
        is_self: bool,
        is_phone: bool,
        revoked: bool,
    },
    /// Authenticated MCP caller bound to a thread on this host.
    McpCaller {
        thread_id: String,
        is_owner_root: bool,
        is_child_or_worker: bool,
    },
    /// Paired phone client (never permitted to orchestrate remote updates).
    PhoneClient,
    /// Unauthenticated caller (always denied).
    Unauthenticated,
}

/// Authenticated caller context passed to [authorize_remote_update].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteUpdateCaller {
    pub role: RemoteUpdateRole,
    pub principal: String,
}

impl RemoteUpdateCaller {
    pub fn host_owner(principal: impl Into<String>) -> Self {
        Self {
            role: RemoteUpdateRole::HostOwner,
            principal: principal.into(),
        }
    }

    pub fn mesh_peer(
        node_id: impl Into<String>,
        has_remote_update_capability: bool,
        is_self: bool,
        is_phone: bool,
        revoked: bool,
    ) -> Self {
        let node_id = node_id.into();
        let principal = format!("peer:{node_id}");
        Self {
            role: RemoteUpdateRole::MeshPeer {
                node_id,
                has_remote_update_capability,
                is_self,
                is_phone,
                revoked,
            },
            principal,
        }
    }

    pub fn mcp_caller(
        thread_id: impl Into<String>,
        is_owner_root: bool,
        is_child_or_worker: bool,
    ) -> Self {
        let thread_id = thread_id.into();
        let principal = format!("mcp:{thread_id}");
        Self {
            role: RemoteUpdateRole::McpCaller {
                thread_id,
                is_owner_root,
                is_child_or_worker,
            },
            principal,
        }
    }

    pub fn phone_client(principal: impl Into<String>) -> Self {
        Self {
            role: RemoteUpdateRole::PhoneClient,
            principal: principal.into(),
        }
    }

    pub fn unauthenticated() -> Self {
        Self {
            role: RemoteUpdateRole::Unauthenticated,
            principal: "anonymous".to_owned(),
        }
    }
}

/// Fail-closed authorization gate for every remote-update read and mutation.
pub fn authorize_remote_update(
    caller: &RemoteUpdateCaller,
    action: RemoteUpdateAction,
) -> Result<(), RemoteUpdateError> {
    match &caller.role {
        RemoteUpdateRole::HostOwner => {
            if caller.principal.trim().is_empty() {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: "missing host owner principal".to_owned(),
                });
            }
            Ok(())
        }
        RemoteUpdateRole::MeshPeer {
            node_id,
            has_remote_update_capability,
            is_self,
            is_phone,
            revoked,
        } => {
            if node_id.trim().is_empty() {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: "mesh peer identity is empty".to_owned(),
                });
            }
            if *is_self {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: "host self-peer is not allowed to invoke remote update".to_owned(),
                });
            }
            if *is_phone {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: "phone peer is not allowed to invoke remote update".to_owned(),
                });
            }
            if *revoked {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: "revoked mesh member is not allowed to invoke remote update".to_owned(),
                });
            }
            if !*has_remote_update_capability {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: format!(
                        "mesh peer lacks RemoteUpdate capability for action '{}'",
                        action.as_str()
                    ),
                });
            }
            Ok(())
        }
        RemoteUpdateRole::McpCaller {
            thread_id,
            is_owner_root,
            is_child_or_worker,
        } => {
            if thread_id.trim().is_empty() {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: "MCP caller thread identity is empty".to_owned(),
                });
            }
            if !action.is_mutating() {
                return Ok(());
            }
            if *is_child_or_worker || !*is_owner_root {
                return Err(RemoteUpdateError::Unauthorized {
                    principal: caller.principal.clone(),
                    reason: format!(
                        "only a top-level owner thread may invoke mutating remote update action '{}'",
                        action.as_str()
                    ),
                });
            }
            Ok(())
        }
        RemoteUpdateRole::PhoneClient => Err(RemoteUpdateError::Unauthorized {
            principal: caller.principal.clone(),
            reason: "phone tokens are not authorized for remote update operations".to_owned(),
        }),
        RemoteUpdateRole::Unauthenticated => Err(RemoteUpdateError::Unauthorized {
            principal: caller.principal.clone(),
            reason: "authentication is required for remote update operations".to_owned(),
        }),
    }
}

/// Outcome of an explicit [RemoteUpdateCoordinator::rollback].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RollbackOutcome {
    RolledBack {
        machine: CanonicalMachineKey,
        restored_version: Option<String>,
        cleared_version: Option<String>,
    },
}

/// Permit returned immediately by [RemoteUpdateCoordinator::issue_session_permit] without blocking
/// on any in-flight remote update or transfer slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPermit {
    pub session_id: u64,
    pub machine: CanonicalMachineKey,
    pub update_in_progress: bool,
    pub phase: UpdatePhase,
}

/// Outcome of [RemoteUpdateCoordinator::pre_stage].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreStageOutcome {
    /// This caller ran the transfer/staging leader operation.
    Staged {
        machine: CanonicalMachineKey,
        artifact: StagedArtifact,
    },
    /// This caller coalesced onto an existing in-flight pre-stage for the same canonical machine.
    Deduplicated {
        machine: CanonicalMachineKey,
        artifact: StagedArtifact,
    },
}

impl PreStageOutcome {
    pub fn machine(&self) -> &CanonicalMachineKey {
        match self {
            Self::Staged { machine, .. } | Self::Deduplicated { machine, .. } => machine,
        }
    }

    pub fn artifact(&self) -> &StagedArtifact {
        match self {
            Self::Staged { artifact, .. } | Self::Deduplicated { artifact, .. } => artifact,
        }
    }

    pub fn is_deduplicated(&self) -> bool {
        matches!(self, Self::Deduplicated { .. })
    }
}

/// Outcome of [RemoteUpdateCoordinator::apply_staged_restart].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// This caller ran the restart hook for the pre-staged artifact.
    Applied {
        machine: CanonicalMachineKey,
        version: String,
    },
    /// This caller coalesced onto an existing in-flight restart for the same canonical machine and version.
    Deduplicated {
        machine: CanonicalMachineKey,
        version: String,
    },
}

/// Errors returned by [RemoteUpdateCoordinator].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteUpdateError {
    #[error("unauthorized remote update caller '{principal}': {reason}")]
    Unauthorized { principal: String, reason: String },
    #[error(transparent)]
    Identity(#[from] IdentityError),
    #[error("invalid target version '{0}'")]
    InvalidVersion(String),
    #[error("invalid staged artifact: {0}")]
    InvalidArtifact(String),
    #[error("another update operation is already in progress for '{machine}'")]
    OperationInProgress { machine: CanonicalMachineKey },
    #[error("no pre-staged release exists for '{machine}'")]
    NotPreStaged { machine: CanonicalMachineKey },
    #[error("no previous version or staged release exists to roll back for '{machine}'")]
    NothingToRollback { machine: CanonicalMachineKey },
    #[error(
        "staged release version mismatch for '{machine}' (expected '{expected}', staged '{staged}')"
    )]
    VersionMismatch {
        machine: CanonicalMachineKey,
        expected: String,
        staged: String,
    },
    #[error("pre-stage transfer failed for '{machine}' ({version}): {reason}")]
    TransferFailed {
        machine: CanonicalMachineKey,
        version: String,
        reason: String,
    },
    #[error("restart failed for '{machine}' ({version}): {reason}")]
    RestartFailed {
        machine: CanonicalMachineKey,
        version: String,
        reason: String,
    },
    #[error("restart failed for '{machine}' ({version}) and rolled back atomically: {reason}")]
    RestartRolledBack {
        machine: CanonicalMachineKey,
        version: String,
        reason: String,
        restored_version: Option<String>,
    },
    #[error("rollback failed for '{machine}' ({version}): {rollback_reason} (trigger: {reason})")]
    RollbackFailed {
        machine: CanonicalMachineKey,
        version: String,
        reason: String,
        rollback_reason: String,
    },
    #[error("update operation for '{machine}' was cancelled")]
    Cancelled { machine: CanonicalMachineKey },
    #[error("remote update coordinator closed")]
    CoordinatorClosed,
}

enum InFlightOp {
    PreStage {
        op_id: u64,
        version: String,
        rx: watch::Receiver<Option<Result<StagedArtifact, RemoteUpdateError>>>,
    },
    Restart {
        op_id: u64,
        version: String,
        rx: watch::Receiver<Option<Result<String, RemoteUpdateError>>>,
    },
    Rollback {
        op_id: u64,
    },
}

impl InFlightOp {
    fn op_id(&self) -> u64 {
        match self {
            Self::PreStage { op_id, .. }
            | Self::Restart { op_id, .. }
            | Self::Rollback { op_id } => *op_id,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedCoordinatorState {
    registry: MachineIdentityRegistry,
    statuses: BTreeMap<CanonicalMachineKey, RemoteUpdateStatus>,
}

fn load_persisted_state(path: &std::path::Path) -> Option<PersistedCoordinatorState> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!(%err, path = %path.display(), "remote update state file unreadable; starting fresh");
            return None;
        }
    };
    let mut parsed: PersistedCoordinatorState = match serde_json::from_slice(&bytes) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!(%err, path = %path.display(), "remote update state file corrupt; starting fresh");
            return None;
        }
    };
    // Any transient in-flight phase left by a previous process cannot still be running.
    for status in parsed.statuses.values_mut() {
        match &status.phase {
            UpdatePhase::Queued { version, .. }
            | UpdatePhase::Transferring { version, .. }
            | UpdatePhase::Restarting { version, .. } => {
                status.phase = UpdatePhase::Failed {
                    version: version.clone(),
                    reason: "interrupted by host restart".to_owned(),
                };
            }
            UpdatePhase::RollingBack { target_version, .. } => {
                status.phase = UpdatePhase::Failed {
                    version: target_version
                        .clone()
                        .unwrap_or_else(|| "unknown".to_owned()),
                    reason: "rollback interrupted by host restart".to_owned(),
                };
            }
            UpdatePhase::Idle
            | UpdatePhase::PreStaged { .. }
            | UpdatePhase::RolledBack { .. }
            | UpdatePhase::Applied { .. }
            | UpdatePhase::Failed { .. } => {}
        }
    }
    Some(parsed)
}

fn persist_state_snapshot(
    state: &Arc<Mutex<CoordinatorState>>,
    persist_lock: &Arc<Mutex<()>>,
    state_path: Option<&std::path::Path>,
) {
    let Some(path) = state_path else {
        return;
    };
    let _write_guard = persist_lock.lock().unwrap_or_else(|p| p.into_inner());
    let snapshot = {
        let guard = state.lock().unwrap_or_else(|p| p.into_inner());
        PersistedCoordinatorState {
            registry: guard.registry.clone(),
            statuses: guard.statuses.clone(),
        }
    };
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(%err, path = %path.display(), "failed to create remote update state directory");
        return;
    }
    let bytes = match serde_json::to_vec_pretty(&snapshot) {
        Ok(b) => b,
        Err(err) => {
            tracing::warn!(%err, "failed to serialize remote update state");
            return;
        }
    };
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4().simple()));
    let write_res: std::io::Result<()> = (|| {
        use std::io::Write as _;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        tracing::warn!(%err, path = %path.display(), "failed to persist remote update state");
    }
}

#[derive(Default)]
struct CoordinatorState {
    registry: MachineIdentityRegistry,
    statuses: BTreeMap<CanonicalMachineKey, RemoteUpdateStatus>,
    in_flight: HashMap<CanonicalMachineKey, InFlightOp>,
}

/// Coordinates remote host updates while enforcing canonical identity deduplication, non-blocking
/// reads/session issuance, bounded host-push concurrency, parallel remote self-downloads, and
/// two-phase pre-staging before restart.
pub struct RemoteUpdateCoordinator {
    state: Arc<Mutex<CoordinatorState>>,
    state_path: Option<PathBuf>,
    persist_lock: Arc<Mutex<()>>,
    host_push_semaphore: Arc<Semaphore>,
    max_host_push_concurrency: usize,
    active_host_pushes: Arc<AtomicUsize>,
    max_host_pushes_observed: Arc<AtomicUsize>,
    active_self_downloads: Arc<AtomicUsize>,
    max_self_downloads_observed: Arc<AtomicUsize>,
    next_session_id: AtomicU64,
    next_op_id: AtomicU64,
}

impl Default for RemoteUpdateCoordinator {
    fn default() -> Self {
        Self::new(
            NonZeroUsize::new(DEFAULT_HOST_PUSH_CONCURRENCY).expect("default concurrency is > 0"),
        )
    }
}

impl RemoteUpdateCoordinator {
    /// Creates an in-memory coordinator with the specified maximum concurrent host-push transfers.
    pub fn new(max_host_push_concurrency: NonZeroUsize) -> Self {
        Self::with_optional_state_path(None, max_host_push_concurrency)
    }

    /// Opens a persistent coordinator backed by `state_path` (atomic mode-0600 JSON writes),
    /// loading any previously recorded targets, staged artifacts, active/previous versions, and
    /// rollback metadata so rollbacks remain available across host restarts.
    pub fn open(state_path: PathBuf, max_host_push_concurrency: NonZeroUsize) -> Self {
        Self::with_optional_state_path(Some(state_path), max_host_push_concurrency)
    }

    fn with_optional_state_path(
        state_path: Option<PathBuf>,
        max_host_push_concurrency: NonZeroUsize,
    ) -> Self {
        let cap = max_host_push_concurrency.get();
        let initial = state_path
            .as_deref()
            .and_then(load_persisted_state)
            .map(|p| CoordinatorState {
                registry: p.registry,
                statuses: p.statuses,
                in_flight: HashMap::new(),
            })
            .unwrap_or_default();
        Self {
            state: Arc::new(Mutex::new(initial)),
            state_path,
            persist_lock: Arc::new(Mutex::new(())),
            host_push_semaphore: Arc::new(Semaphore::new(cap)),
            max_host_push_concurrency: cap,
            active_host_pushes: Arc::new(AtomicUsize::new(0)),
            max_host_pushes_observed: Arc::new(AtomicUsize::new(0)),
            active_self_downloads: Arc::new(AtomicUsize::new(0)),
            max_self_downloads_observed: Arc::new(AtomicUsize::new(0)),
            next_session_id: AtomicU64::new(1),
            next_op_id: AtomicU64::new(1),
        }
    }

    fn persist(&self) {
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CoordinatorState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Registers a physical machine and its known aliases. Refuses merging distinct `device_id`s
    /// and refuses merging two keys that both have active in-flight operations.
    pub fn register_machine(
        &self,
        input: MachineIdentityInput,
    ) -> Result<CanonicalMachineKey, IdentityError> {
        let winner = {
            let mut guard = self.lock();
            let CoordinatorState {
                registry,
                statuses,
                in_flight,
            } = &mut *guard;
            let (winner, migrated) =
                registry.register_with_migrations(input, |k| in_flight.contains_key(k))?;
            for old_key in migrated {
                if !in_flight.contains_key(&winner)
                    && let Some(op) = in_flight.remove(&old_key)
                {
                    in_flight.insert(winner.clone(), op);
                }
                if !in_flight.contains_key(&old_key)
                    && let Some(mut old_status) = statuses.remove(&old_key)
                {
                    old_status.machine = winner.clone();
                    statuses.entry(winner.clone()).or_insert(old_status);
                }
            }
            winner
        };
        self.persist();
        Ok(winner)
    }

    /// Imports `MeshBinding` records into the identity registry, skipping and reporting conflicts
    /// instead of aborting the batch.
    pub fn import_mesh_bindings(&self, bindings: &[MeshBinding]) -> ImportReport {
        let mut report = ImportReport::default();
        for b in bindings {
            match self.register_machine(MachineIdentityInput {
                device_id: Some(b.device_id.clone()),
                pen_node_id: Some(b.pen_node_id.clone()),
                ..Default::default()
            }) {
                Ok(_) => report.imported += 1,
                Err(err) => report.skipped_conflicts.push((b.device_id.clone(), err)),
            }
        }
        report
    }

    /// Imports bound Pen members (`(pen_node_id, device_id, name)` from `PenLinks::bound_members`),
    /// skipping and reporting conflicts instead of aborting the batch.
    pub fn import_pen_members(&self, members: &[(String, String, String)]) -> ImportReport {
        let mut report = ImportReport::default();
        for (pen_node_id, device_id, name) in members {
            match self.register_machine(MachineIdentityInput {
                device_id: Some(device_id.clone()),
                pen_node_id: Some(pen_node_id.clone()),
                name: (!name.trim().is_empty()).then(|| name.clone()),
                ..Default::default()
            }) {
                Ok(_) => report.imported += 1,
                Err(err) => report.skipped_conflicts.push((device_id.clone(), err)),
            }
        }
        report
    }

    /// Resolves any alias to its canonical machine key without blocking on active transfers.
    pub fn resolve_target(&self, target: &str) -> Result<CanonicalMachineKey, IdentityError> {
        let guard = self.lock();
        guard.registry.resolve_or_canonicalize(target)
    }

    /// Non-blocking status lookup for `target` (any registered alias or canonical key).
    pub fn status(&self, target: &str) -> Option<RemoteUpdateStatus> {
        let guard = self.lock();
        let key = guard.registry.resolve_or_canonicalize(target).ok()?;
        guard.statuses.get(&key).cloned()
    }

    /// Non-blocking snapshot of every tracked machine's update status, sorted by canonical key.
    pub fn snapshot(&self) -> Vec<RemoteUpdateStatus> {
        let guard = self.lock();
        guard.statuses.values().cloned().collect()
    }

    /// Non-blocking check for whether an update or restart is currently in flight for `target`.
    pub fn is_updating(&self, target: &str) -> bool {
        let guard = self.lock();
        guard
            .registry
            .resolve_or_canonicalize(target)
            .ok()
            .is_some_and(|key| guard.in_flight.contains_key(&key))
    }

    /// Non-blocking session permit issuance: ALWAYS succeeds immediately without waiting on any
    /// active remote update lock, semaphore permit, or transfer.
    pub fn issue_session_permit(&self, target: &str) -> Result<SessionPermit, IdentityError> {
        let (machine, update_in_progress, phase) = {
            let guard = self.lock();
            let machine = guard.registry.resolve_or_canonicalize(target)?;
            let update_in_progress = guard.in_flight.contains_key(&machine);
            let phase = guard
                .statuses
                .get(&machine)
                .map(|s| s.phase.clone())
                .unwrap_or(UpdatePhase::Idle);
            (machine, update_in_progress, phase)
        };
        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        Ok(SessionPermit {
            session_id,
            machine,
            update_in_progress,
            phase,
        })
    }

    pub fn max_host_push_concurrency(&self) -> usize {
        self.max_host_push_concurrency
    }

    pub fn available_host_push_permits(&self) -> usize {
        self.host_push_semaphore.available_permits()
    }

    pub fn active_host_pushes(&self) -> usize {
        self.active_host_pushes.load(Ordering::SeqCst)
    }

    pub fn max_host_pushes_observed(&self) -> usize {
        self.max_host_pushes_observed.load(Ordering::SeqCst)
    }

    pub fn active_self_downloads(&self) -> usize {
        self.active_self_downloads.load(Ordering::SeqCst)
    }

    pub fn max_self_downloads_observed(&self) -> usize {
        self.max_self_downloads_observed.load(Ordering::SeqCst)
    }

    /// Phase 1 (pre-stage): transfers, verifies, and stages `version` on `target` WITHOUT
    /// restarting the running remote host.
    ///
    /// - Deduplicates concurrent requests across all aliases of the same canonical machine.
    /// - Enforces bounded host-push concurrency for [TransferMode::HostPush].
    /// - Allows unrestricted parallelism across distinct machines for
    ///   [TransferMode::RemoteSelfDownload].
    /// - Releases permits and in-flight slots automatically on drop/cancellation/failure.
    pub async fn pre_stage<F, Fut>(
        &self,
        target: &str,
        version: &str,
        transfer_mode: TransferMode,
        stage_fn: F,
    ) -> Result<PreStageOutcome, RemoteUpdateError>
    where
        F: FnOnce(CanonicalMachineKey) -> Fut,
        Fut: Future<Output = Result<StagedArtifact, String>>,
    {
        let version = version.trim();
        if version.is_empty() {
            return Err(RemoteUpdateError::InvalidVersion(version.to_owned()));
        }

        // Single-flight registration under short mutex (dropped before any .await).
        enum Slot {
            Leader {
                machine: CanonicalMachineKey,
                guard: PreStageGuard,
            },
            Follower {
                machine: CanonicalMachineKey,
                rx: watch::Receiver<Option<Result<StagedArtifact, RemoteUpdateError>>>,
            },
        }

        let slot = {
            let mut state = self.lock();
            let machine =
                state
                    .registry
                    .resolve(target)
                    .ok_or_else(|| IdentityError::UnknownTarget {
                        target: target.to_owned(),
                    })?;
            match state.in_flight.get(&machine) {
                Some(InFlightOp::PreStage {
                    version: in_flight_version,
                    rx,
                    ..
                }) if in_flight_version == version => {
                    let rx = rx.clone();
                    let entry = state
                        .statuses
                        .entry(machine.clone())
                        .or_insert_with(|| RemoteUpdateStatus::idle(machine.clone()));
                    entry.coalesced_requests += 1;
                    Slot::Follower { machine, rx }
                }
                Some(_) => {
                    return Err(RemoteUpdateError::OperationInProgress { machine });
                }
                None => {
                    let op_id = self.next_op_id.fetch_add(1, Ordering::Relaxed);
                    let (tx, rx) = watch::channel(None);
                    state.in_flight.insert(
                        machine.clone(),
                        InFlightOp::PreStage {
                            op_id,
                            version: version.to_owned(),
                            rx,
                        },
                    );
                    let entry = state
                        .statuses
                        .entry(machine.clone())
                        .or_insert_with(|| RemoteUpdateStatus::idle(machine.clone()));
                    entry.phase = match transfer_mode {
                        TransferMode::HostPush => UpdatePhase::Queued {
                            version: version.to_owned(),
                            transfer_mode,
                        },
                        TransferMode::RemoteSelfDownload => UpdatePhase::Transferring {
                            version: version.to_owned(),
                            transfer_mode,
                        },
                    };
                    Slot::Leader {
                        machine: machine.clone(),
                        guard: PreStageGuard {
                            state: Arc::clone(&self.state),
                            persist_lock: Arc::clone(&self.persist_lock),
                            state_path: self.state_path.clone(),
                            op_id,
                            machine,
                            version: version.to_owned(),
                            tx,
                            completed: false,
                        },
                    }
                }
            }
        };

        match slot {
            Slot::Follower { machine, mut rx } => loop {
                if let Some(result) = rx.borrow().clone() {
                    return result
                        .map(|artifact| PreStageOutcome::Deduplicated { machine, artifact });
                }
                if rx.changed().await.is_err() {
                    return Err(RemoteUpdateError::Cancelled { machine });
                }
            },
            Slot::Leader { machine, guard } => {
                // Acquire bounded semaphore permit ONLY for HostPush; RemoteSelfDownload bypasses it.
                let _push_permit = match transfer_mode {
                    TransferMode::HostPush => {
                        let permit = self
                            .host_push_semaphore
                            .clone()
                            .acquire_owned()
                            .await
                            .map_err(|_| RemoteUpdateError::CoordinatorClosed)?;
                        {
                            let mut state = self.lock();
                            if let Some(status) = state.statuses.get_mut(&machine) {
                                status.phase = UpdatePhase::Transferring {
                                    version: version.to_owned(),
                                    transfer_mode,
                                };
                            }
                        }
                        Some(permit)
                    }
                    TransferMode::RemoteSelfDownload => None,
                };

                let _active_guard = match transfer_mode {
                    TransferMode::HostPush => ActiveCounterGuard::enter(
                        Arc::clone(&self.active_host_pushes),
                        Arc::clone(&self.max_host_pushes_observed),
                    ),
                    TransferMode::RemoteSelfDownload => ActiveCounterGuard::enter(
                        Arc::clone(&self.active_self_downloads),
                        Arc::clone(&self.max_self_downloads_observed),
                    ),
                };

                let result = match stage_fn(machine.clone()).await {
                    Ok(mut artifact) => {
                        artifact.checksum_sha256 = artifact.checksum_sha256.to_ascii_lowercase();
                        match artifact.validate(version) {
                            Ok(()) => Ok(artifact),
                            Err(msg) => Err(RemoteUpdateError::InvalidArtifact(msg)),
                        }
                    }
                    Err(reason) => Err(RemoteUpdateError::TransferFailed {
                        machine: machine.clone(),
                        version: version.to_owned(),
                        reason,
                    }),
                };

                match result {
                    Ok(artifact) => {
                        guard.finish_ok(artifact.clone());
                        Ok(PreStageOutcome::Staged { machine, artifact })
                    }
                    Err(err) => {
                        guard.finish_err(err.clone());
                        Err(err)
                    }
                }
            }
        }
    }

    /// Phase 2 (apply restart): validates that a matching pre-staged artifact exists for `target`,
    /// executes `restart_fn` without re-transferring or consuming a host-push slot, and transitions
    /// status to [UpdatePhase::Applied] (or records [UpdatePhase::Failed] while preserving the
    /// staged artifact for retry/rollback).
    pub async fn apply_staged_restart<F, Fut>(
        &self,
        target: &str,
        expected_version: &str,
        restart_fn: F,
    ) -> Result<ApplyOutcome, RemoteUpdateError>
    where
        F: FnOnce(CanonicalMachineKey, StagedArtifact) -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let expected_version = expected_version.trim();
        if expected_version.is_empty() {
            return Err(RemoteUpdateError::InvalidVersion(
                expected_version.to_owned(),
            ));
        }

        enum Slot {
            Leader {
                machine: CanonicalMachineKey,
                staged: StagedArtifact,
                guard: RestartGuard,
            },
            Follower {
                machine: CanonicalMachineKey,
                rx: watch::Receiver<Option<Result<String, RemoteUpdateError>>>,
            },
        }

        let slot = {
            let mut state = self.lock();
            let machine =
                state
                    .registry
                    .resolve(target)
                    .ok_or_else(|| IdentityError::UnknownTarget {
                        target: target.to_owned(),
                    })?;
            match state.in_flight.get(&machine) {
                Some(InFlightOp::Restart { version, rx, .. }) if version == expected_version => {
                    let rx = rx.clone();
                    if let Some(entry) = state.statuses.get_mut(&machine) {
                        entry.coalesced_requests += 1;
                    }
                    Slot::Follower { machine, rx }
                }
                Some(_) => {
                    return Err(RemoteUpdateError::OperationInProgress { machine });
                }
                None => {
                    let staged = state
                        .statuses
                        .get(&machine)
                        .and_then(|s| s.staged.clone())
                        .ok_or_else(|| RemoteUpdateError::NotPreStaged {
                            machine: machine.clone(),
                        })?;
                    if staged.version != expected_version {
                        return Err(RemoteUpdateError::VersionMismatch {
                            machine,
                            expected: expected_version.to_owned(),
                            staged: staged.version,
                        });
                    }
                    let previous_version = state
                        .statuses
                        .get(&machine)
                        .and_then(|s| s.active_version.clone());
                    let op_id = self.next_op_id.fetch_add(1, Ordering::Relaxed);
                    let (tx, rx) = watch::channel(None);
                    state.in_flight.insert(
                        machine.clone(),
                        InFlightOp::Restart {
                            op_id,
                            version: expected_version.to_owned(),
                            rx,
                        },
                    );
                    if let Some(entry) = state.statuses.get_mut(&machine) {
                        entry.phase = UpdatePhase::Restarting {
                            version: staged.version.clone(),
                            staged_path: staged.staged_path.clone(),
                        };
                    }
                    Slot::Leader {
                        machine: machine.clone(),
                        staged,
                        guard: RestartGuard {
                            state: Arc::clone(&self.state),
                            persist_lock: Arc::clone(&self.persist_lock),
                            state_path: self.state_path.clone(),
                            op_id,
                            machine,
                            version: expected_version.to_owned(),
                            previous_version,
                            tx,
                            completed: false,
                        },
                    }
                }
            }
        };

        match slot {
            Slot::Follower { machine, mut rx } => loop {
                if let Some(result) = rx.borrow().clone() {
                    return result.map(|version| ApplyOutcome::Deduplicated { machine, version });
                }
                if rx.changed().await.is_err() {
                    return Err(RemoteUpdateError::Cancelled { machine });
                }
            },
            Slot::Leader {
                machine,
                staged,
                guard,
            } => match restart_fn(machine.clone(), staged).await {
                Ok(()) => {
                    let version = expected_version.to_owned();
                    guard.finish_ok(version.clone());
                    Ok(ApplyOutcome::Applied { machine, version })
                }
                Err(reason) => {
                    let err = RemoteUpdateError::RestartFailed {
                        machine: machine.clone(),
                        version: expected_version.to_owned(),
                        reason,
                    };
                    guard.finish_err(err.clone());
                    Err(err)
                }
            },
        }
    }

    /// Records the currently running version for a registered target so atomic rollback knows
    /// which version to restore if a later restart fails.
    pub fn set_active_version(
        &self,
        target: &str,
        version: &str,
    ) -> Result<CanonicalMachineKey, RemoteUpdateError> {
        let version = version.trim();
        if version.is_empty() {
            return Err(RemoteUpdateError::InvalidVersion(version.to_owned()));
        }
        let machine = {
            let mut state = self.lock();
            let machine =
                state
                    .registry
                    .resolve(target)
                    .ok_or_else(|| IdentityError::UnknownTarget {
                        target: target.to_owned(),
                    })?;
            if state.in_flight.contains_key(&machine) {
                return Err(RemoteUpdateError::OperationInProgress { machine });
            }
            let entry = state
                .statuses
                .entry(machine.clone())
                .or_insert_with(|| RemoteUpdateStatus::idle(machine.clone()));
            entry.active_version = Some(version.to_owned());
            machine
        };
        self.persist();
        Ok(machine)
    }

    /// Phase 2 (apply restart with atomic rollback guard): validates the staged artifact,
    /// snapshots the previous active/staged state, runs `restart_fn` and `verify_fn`, and if
    /// either fails, executes `rollback_fn` atomically inside a detached task that owns the
    /// single-flight slot so dropping the caller future mid-restart or mid-rollback cannot abort
    /// rollback completion.
    ///
    /// - If `rollback_fn` succeeds, restores the previous active version, transitions to
    ///   [UpdatePhase::RolledBack], preserves rollback metadata in [RemoteUpdateStatus::last_rollback],
    ///   and returns [RemoteUpdateError::RestartRolledBack].
    /// - If `rollback_fn` fails, marks [UpdatePhase::Failed] and surfaces
    ///   [RemoteUpdateError::RollbackFailed].
    pub async fn apply_staged_restart_with_rollback<R, RFut, V, VFut, B, BFut>(
        &self,
        target: &str,
        expected_version: &str,
        restart_fn: R,
        verify_fn: V,
        rollback_fn: B,
    ) -> Result<ApplyOutcome, RemoteUpdateError>
    where
        R: FnOnce(CanonicalMachineKey, StagedArtifact) -> RFut + Send + 'static,
        RFut: Future<Output = Result<(), String>> + Send + 'static,
        V: FnOnce(CanonicalMachineKey, StagedArtifact) -> VFut + Send + 'static,
        VFut: Future<Output = Result<(), String>> + Send + 'static,
        B: FnOnce(CanonicalMachineKey, RollbackSnapshot) -> BFut + Send + 'static,
        BFut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let expected_version = expected_version.trim();
        if expected_version.is_empty() {
            return Err(RemoteUpdateError::InvalidVersion(
                expected_version.to_owned(),
            ));
        }

        enum Slot {
            Leader {
                machine: CanonicalMachineKey,
                staged: Box<StagedArtifact>,
                snapshot: Box<RollbackSnapshot>,
                guard: Box<RestartGuard>,
            },
            Follower {
                machine: CanonicalMachineKey,
                rx: watch::Receiver<Option<Result<String, RemoteUpdateError>>>,
            },
        }

        let slot = {
            let mut state = self.lock();
            let machine =
                state
                    .registry
                    .resolve(target)
                    .ok_or_else(|| IdentityError::UnknownTarget {
                        target: target.to_owned(),
                    })?;
            match state.in_flight.get(&machine) {
                Some(InFlightOp::Restart { version, rx, .. }) if version == expected_version => {
                    let rx = rx.clone();
                    if let Some(entry) = state.statuses.get_mut(&machine) {
                        entry.coalesced_requests += 1;
                    }
                    Slot::Follower { machine, rx }
                }
                Some(_) => {
                    return Err(RemoteUpdateError::OperationInProgress { machine });
                }
                None => {
                    let existing = state.statuses.get(&machine);
                    let staged = existing.and_then(|s| s.staged.clone()).ok_or_else(|| {
                        RemoteUpdateError::NotPreStaged {
                            machine: machine.clone(),
                        }
                    })?;
                    if staged.version != expected_version {
                        return Err(RemoteUpdateError::VersionMismatch {
                            machine,
                            expected: expected_version.to_owned(),
                            staged: staged.version,
                        });
                    }
                    let previous_version = existing.and_then(|s| s.active_version.clone());
                    let snapshot = RollbackSnapshot {
                        previous_version: previous_version.clone(),
                        previous_staged: Some(staged.clone()),
                        failed_version: Some(expected_version.to_owned()),
                        rolled_back_at: None,
                        reason: None,
                    };
                    let op_id = self.next_op_id.fetch_add(1, Ordering::Relaxed);
                    let (tx, rx) = watch::channel(None);
                    state.in_flight.insert(
                        machine.clone(),
                        InFlightOp::Restart {
                            op_id,
                            version: expected_version.to_owned(),
                            rx,
                        },
                    );
                    if let Some(entry) = state.statuses.get_mut(&machine) {
                        entry.phase = UpdatePhase::Restarting {
                            version: staged.version.clone(),
                            staged_path: staged.staged_path.clone(),
                        };
                    }
                    Slot::Leader {
                        machine: machine.clone(),
                        staged: Box::new(staged),
                        snapshot: Box::new(snapshot),
                        guard: Box::new(RestartGuard {
                            state: Arc::clone(&self.state),
                            persist_lock: Arc::clone(&self.persist_lock),
                            state_path: self.state_path.clone(),
                            op_id,
                            machine,
                            version: expected_version.to_owned(),
                            previous_version,
                            tx,
                            completed: false,
                        }),
                    }
                }
            }
        };

        match slot {
            Slot::Follower { machine, mut rx } => loop {
                if let Some(result) = rx.borrow().clone() {
                    return result.map(|version| ApplyOutcome::Deduplicated { machine, version });
                }
                if rx.changed().await.is_err() {
                    return Err(RemoteUpdateError::Cancelled { machine });
                }
            },
            Slot::Leader {
                machine,
                staged,
                mut snapshot,
                guard,
            } => {
                // Run restart + verify + rollback inside a detached task owning `guard` so
                // dropping the caller's request future (e.g. client disconnect) NEVER interrupts
                // atomic rollback completion.
                let expected_version = expected_version.to_owned();
                let (done_tx, done_rx) = tokio::sync::oneshot::channel();
                let machine_for_cancel = machine.clone();
                tokio::spawn(async move {
                    let staged = *staged;
                    let failure_reason = match restart_fn(machine.clone(), staged.clone()).await {
                        Ok(()) => match verify_fn(machine.clone(), staged).await {
                            Ok(()) => {
                                let version = expected_version;
                                guard.finish_ok(version.clone());
                                let _ =
                                    done_tx.send(Ok(ApplyOutcome::Applied { machine, version }));
                                return;
                            }
                            Err(reason) => format!("post-restart verification failed: {reason}"),
                        },
                        Err(reason) => reason,
                    };

                    guard.mark_rolling_back(
                        snapshot.previous_version.clone(),
                        failure_reason.clone(),
                    );
                    snapshot.reason = Some(failure_reason.clone());
                    let outcome = match rollback_fn(machine.clone(), (*snapshot).clone()).await {
                        Ok(()) => {
                            snapshot.rolled_back_at = Some(crate::util::now_rfc3339());
                            let restored_version = snapshot.previous_version.clone();
                            let err = RemoteUpdateError::RestartRolledBack {
                                machine,
                                version: expected_version,
                                reason: failure_reason.clone(),
                                restored_version,
                            };
                            guard.finish_rolled_back(*snapshot, failure_reason, err.clone());
                            Err(err)
                        }
                        Err(rollback_reason) => {
                            let err = RemoteUpdateError::RollbackFailed {
                                machine,
                                version: expected_version,
                                reason: failure_reason,
                                rollback_reason,
                            };
                            guard.finish_err(err.clone());
                            Err(err)
                        }
                    };
                    let _ = done_tx.send(outcome);
                });
                done_rx.await.unwrap_or(Err(RemoteUpdateError::Cancelled {
                    machine: machine_for_cancel,
                }))
            }
        }
    }

    /// Explicitly rolls back a registered machine to its recorded previous version (or clears a
    /// staged/applied target) under the single-flight lock inside a detached task so dropping the
    /// caller future cannot abort rollback mid-flight. Refuses unknown targets, concurrent
    /// conflicting operations, and repeated rollbacks when nothing remains to roll back.
    pub async fn rollback<F, Fut>(
        &self,
        target: &str,
        reason: &str,
        rollback_fn: F,
    ) -> Result<RollbackOutcome, RemoteUpdateError>
    where
        F: FnOnce(CanonicalMachineKey, RollbackSnapshot) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let reason = if reason.trim().is_empty() {
            "explicit rollback requested".to_owned()
        } else {
            reason.trim().to_owned()
        };

        let (machine, mut snapshot, cleared_version, guard) = {
            let mut state = self.lock();
            let machine =
                state
                    .registry
                    .resolve(target)
                    .ok_or_else(|| IdentityError::UnknownTarget {
                        target: target.to_owned(),
                    })?;
            if state.in_flight.contains_key(&machine) {
                return Err(RemoteUpdateError::OperationInProgress { machine });
            }
            let existing = state.statuses.get(&machine);
            let previous_version = existing.and_then(|s| s.previous_version.clone());
            let active_version = existing.and_then(|s| s.active_version.clone());
            let staged = existing.and_then(|s| s.staged.clone());
            if previous_version.is_none() && staged.is_none() {
                return Err(RemoteUpdateError::NothingToRollback { machine });
            }
            let cleared_version = staged
                .as_ref()
                .map(|s| s.version.clone())
                .or(active_version.clone());
            let restored_target = previous_version.clone().or(active_version);
            let snapshot = RollbackSnapshot {
                previous_version: restored_target.clone(),
                previous_staged: staged,
                failed_version: cleared_version.clone(),
                rolled_back_at: None,
                reason: Some(reason.clone()),
            };
            let op_id = self.next_op_id.fetch_add(1, Ordering::Relaxed);
            state
                .in_flight
                .insert(machine.clone(), InFlightOp::Rollback { op_id });
            let entry = state
                .statuses
                .entry(machine.clone())
                .or_insert_with(|| RemoteUpdateStatus::idle(machine.clone()));
            entry.phase = UpdatePhase::RollingBack {
                target_version: restored_target,
                reason: reason.clone(),
            };
            let guard = RollbackGuard {
                state: Arc::clone(&self.state),
                persist_lock: Arc::clone(&self.persist_lock),
                state_path: self.state_path.clone(),
                op_id,
                machine: machine.clone(),
                failed_version: cleared_version
                    .clone()
                    .unwrap_or_else(|| "unknown".to_owned()),
                completed: false,
            };
            (machine, snapshot, cleared_version, guard)
        };

        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let machine_for_cancel = machine.clone();
        tokio::spawn(async move {
            let outcome = match rollback_fn(machine.clone(), snapshot.clone()).await {
                Ok(()) => {
                    snapshot.rolled_back_at = Some(crate::util::now_rfc3339());
                    let restored_version = snapshot.previous_version.clone();
                    guard.finish_ok(snapshot, reason);
                    Ok(RollbackOutcome::RolledBack {
                        machine,
                        restored_version,
                        cleared_version,
                    })
                }
                Err(rollback_reason) => {
                    let err = RemoteUpdateError::RollbackFailed {
                        machine,
                        version: cleared_version.unwrap_or_else(|| "unknown".to_owned()),
                        reason,
                        rollback_reason,
                    };
                    guard.finish_err(err.to_string());
                    Err(err)
                }
            };
            let _ = done_tx.send(outcome);
        });
        done_rx.await.unwrap_or(Err(RemoteUpdateError::Cancelled {
            machine: machine_for_cancel,
        }))
    }

    /// Authorized read of one machine's status.
    pub fn authorized_status(
        &self,
        caller: &RemoteUpdateCaller,
        target: &str,
    ) -> Result<Option<RemoteUpdateStatus>, RemoteUpdateError> {
        authorize_remote_update(caller, RemoteUpdateAction::ReadStatus)?;
        Ok(self.status(target))
    }

    /// Authorized snapshot of every tracked machine's status.
    pub fn authorized_snapshot(
        &self,
        caller: &RemoteUpdateCaller,
    ) -> Result<Vec<RemoteUpdateStatus>, RemoteUpdateError> {
        authorize_remote_update(caller, RemoteUpdateAction::ReadStatus)?;
        Ok(self.snapshot())
    }

    /// Authorized registration of a remote machine target.
    pub fn authorized_register_machine(
        &self,
        caller: &RemoteUpdateCaller,
        input: MachineIdentityInput,
    ) -> Result<CanonicalMachineKey, RemoteUpdateError> {
        authorize_remote_update(caller, RemoteUpdateAction::RegisterTarget)?;
        self.register_machine(input).map_err(Into::into)
    }

    /// Authorized phase 1 pre-staging.
    pub async fn authorized_pre_stage<F, Fut>(
        &self,
        caller: &RemoteUpdateCaller,
        target: &str,
        version: &str,
        transfer_mode: TransferMode,
        stage_fn: F,
    ) -> Result<PreStageOutcome, RemoteUpdateError>
    where
        F: FnOnce(CanonicalMachineKey) -> Fut,
        Fut: Future<Output = Result<StagedArtifact, String>>,
    {
        authorize_remote_update(caller, RemoteUpdateAction::PreStage)?;
        self.pre_stage(target, version, transfer_mode, stage_fn)
            .await
    }

    /// Authorized phase 2 apply-staged-restart with atomic rollback guard.
    pub async fn authorized_apply_staged_restart_with_rollback<R, RFut, V, VFut, B, BFut>(
        &self,
        caller: &RemoteUpdateCaller,
        target: &str,
        expected_version: &str,
        restart_fn: R,
        verify_fn: V,
        rollback_fn: B,
    ) -> Result<ApplyOutcome, RemoteUpdateError>
    where
        R: FnOnce(CanonicalMachineKey, StagedArtifact) -> RFut + Send + 'static,
        RFut: Future<Output = Result<(), String>> + Send + 'static,
        V: FnOnce(CanonicalMachineKey, StagedArtifact) -> VFut + Send + 'static,
        VFut: Future<Output = Result<(), String>> + Send + 'static,
        B: FnOnce(CanonicalMachineKey, RollbackSnapshot) -> BFut + Send + 'static,
        BFut: Future<Output = Result<(), String>> + Send + 'static,
    {
        authorize_remote_update(caller, RemoteUpdateAction::ApplyStagedRestart)?;
        self.apply_staged_restart_with_rollback(
            target,
            expected_version,
            restart_fn,
            verify_fn,
            rollback_fn,
        )
        .await
    }

    /// Authorized explicit atomic rollback.
    pub async fn authorized_rollback<F, Fut>(
        &self,
        caller: &RemoteUpdateCaller,
        target: &str,
        reason: &str,
        rollback_fn: F,
    ) -> Result<RollbackOutcome, RemoteUpdateError>
    where
        F: FnOnce(CanonicalMachineKey, RollbackSnapshot) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        authorize_remote_update(caller, RemoteUpdateAction::Rollback)?;
        self.rollback(target, reason, rollback_fn).await
    }
}

/// RAII counter guard ensuring active concurrency counters decrement even on panic or drop.
struct ActiveCounterGuard {
    active: Arc<AtomicUsize>,
}

impl ActiveCounterGuard {
    fn enter(active: Arc<AtomicUsize>, max_observed: Arc<AtomicUsize>) -> Self {
        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
        max_observed.fetch_max(now, Ordering::SeqCst);
        Self { active }
    }
}

impl Drop for ActiveCounterGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// RAII single-flight guard for `pre_stage`: guarantees the in-flight slot is cleared (only when
/// its `op_id` still matches this operation) and any coalesced followers wake up even if the
/// leader task is dropped/cancelled or panics.
struct PreStageGuard {
    state: Arc<Mutex<CoordinatorState>>,
    persist_lock: Arc<Mutex<()>>,
    state_path: Option<PathBuf>,
    op_id: u64,
    machine: CanonicalMachineKey,
    version: String,
    tx: watch::Sender<Option<Result<StagedArtifact, RemoteUpdateError>>>,
    completed: bool,
}

impl PreStageGuard {
    fn take_owned_slot(&self, state: &mut CoordinatorState) -> Option<CanonicalMachineKey> {
        let key = state
            .registry
            .resolve(&self.machine.0)
            .unwrap_or_else(|| self.machine.clone());
        if state
            .in_flight
            .get(&key)
            .is_some_and(|op| op.op_id() == self.op_id)
        {
            state.in_flight.remove(&key);
            return Some(key);
        }
        if state
            .in_flight
            .get(&self.machine)
            .is_some_and(|op| op.op_id() == self.op_id)
        {
            state.in_flight.remove(&self.machine);
            return Some(self.machine.clone());
        }
        None
    }

    fn finish_ok(mut self, artifact: StagedArtifact) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.phase = UpdatePhase::PreStaged {
                    version: artifact.version.clone(),
                    staged_path: artifact.staged_path.clone(),
                    checksum_sha256: artifact.checksum_sha256.clone(),
                };
                entry.staged = Some(artifact.clone());
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        let _ = self.tx.send(Some(Ok(artifact)));
        self.completed = true;
    }

    fn finish_err(mut self, err: RemoteUpdateError) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.phase = UpdatePhase::Failed {
                    version: self.version.clone(),
                    reason: err.to_string(),
                };
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        let _ = self.tx.send(Some(Err(err)));
        self.completed = true;
    }
}

impl Drop for PreStageGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let err = RemoteUpdateError::Cancelled {
            machine: self.machine.clone(),
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.phase = UpdatePhase::Failed {
                    version: self.version.clone(),
                    reason: err.to_string(),
                };
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        let _ = self.tx.send(Some(Err(err)));
    }
}

/// RAII single-flight guard for `apply_staged_restart`: preserves `staged` on failure or
/// cancellation so rollback/retry never loses the verified staged artifact, tracks the previous
/// active version for atomic rollback, and only clears its own `op_id` slot.
struct RestartGuard {
    state: Arc<Mutex<CoordinatorState>>,
    persist_lock: Arc<Mutex<()>>,
    state_path: Option<PathBuf>,
    op_id: u64,
    machine: CanonicalMachineKey,
    version: String,
    previous_version: Option<String>,
    tx: watch::Sender<Option<Result<String, RemoteUpdateError>>>,
    completed: bool,
}

impl RestartGuard {
    fn take_owned_slot(&self, state: &mut CoordinatorState) -> Option<CanonicalMachineKey> {
        let key = state
            .registry
            .resolve(&self.machine.0)
            .unwrap_or_else(|| self.machine.clone());
        if state
            .in_flight
            .get(&key)
            .is_some_and(|op| op.op_id() == self.op_id)
        {
            state.in_flight.remove(&key);
            return Some(key);
        }
        if state
            .in_flight
            .get(&self.machine)
            .is_some_and(|op| op.op_id() == self.op_id)
        {
            state.in_flight.remove(&self.machine);
            return Some(self.machine.clone());
        }
        None
    }

    fn mark_rolling_back(&self, target_version: Option<String>, reason: String) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let key = state
            .registry
            .resolve(&self.machine.0)
            .unwrap_or_else(|| self.machine.clone());
        if state
            .in_flight
            .get(&key)
            .is_some_and(|op| op.op_id() == self.op_id)
            && let Some(entry) = state.statuses.get_mut(&key)
        {
            entry.phase = UpdatePhase::RollingBack {
                target_version,
                reason,
            };
        }
    }

    fn finish_ok(mut self, version: String) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                if let Some(prev) = self.previous_version.clone()
                    && prev != version
                {
                    entry.previous_version = Some(prev);
                }
                entry.phase = UpdatePhase::Applied {
                    version: version.clone(),
                };
                entry.active_version = Some(version.clone());
                entry.staged = None;
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        let _ = self.tx.send(Some(Ok(version)));
        self.completed = true;
    }

    fn finish_rolled_back(
        mut self,
        snapshot: RollbackSnapshot,
        reason: String,
        err: RemoteUpdateError,
    ) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.active_version = snapshot.previous_version.clone();
                entry.staged = snapshot.previous_staged.clone();
                entry.phase = UpdatePhase::RolledBack {
                    restored_version: snapshot.previous_version.clone(),
                    failed_version: snapshot.failed_version.clone(),
                    reason,
                };
                entry.last_rollback = Some(snapshot);
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        let _ = self.tx.send(Some(Err(err)));
        self.completed = true;
    }

    fn finish_err(mut self, err: RemoteUpdateError) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.phase = UpdatePhase::Failed {
                    version: self.version.clone(),
                    reason: err.to_string(),
                };
                // Preserve `entry.staged` so the operator can retry or roll back cleanly.
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        let _ = self.tx.send(Some(Err(err)));
        self.completed = true;
    }
}

impl Drop for RestartGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let err = RemoteUpdateError::Cancelled {
            machine: self.machine.clone(),
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.phase = UpdatePhase::Failed {
                    version: self.version.clone(),
                    reason: err.to_string(),
                };
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        let _ = self.tx.send(Some(Err(err)));
    }
}

/// RAII single-flight guard for explicit [RemoteUpdateCoordinator::rollback]: guarantees the
/// in-flight slot is released and state is finalized atomically even on cancellation or panic.
pub struct RollbackGuard {
    state: Arc<Mutex<CoordinatorState>>,
    persist_lock: Arc<Mutex<()>>,
    state_path: Option<PathBuf>,
    op_id: u64,
    machine: CanonicalMachineKey,
    failed_version: String,
    completed: bool,
}

impl RollbackGuard {
    fn take_owned_slot(&self, state: &mut CoordinatorState) -> Option<CanonicalMachineKey> {
        let key = state
            .registry
            .resolve(&self.machine.0)
            .unwrap_or_else(|| self.machine.clone());
        if state
            .in_flight
            .get(&key)
            .is_some_and(|op| op.op_id() == self.op_id)
        {
            state.in_flight.remove(&key);
            return Some(key);
        }
        if state
            .in_flight
            .get(&self.machine)
            .is_some_and(|op| op.op_id() == self.op_id)
        {
            state.in_flight.remove(&self.machine);
            return Some(self.machine.clone());
        }
        None
    }

    fn finish_ok(mut self, snapshot: RollbackSnapshot, reason: String) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.active_version = snapshot.previous_version.clone();
                entry.previous_version = None;
                entry.staged = None;
                entry.phase = UpdatePhase::RolledBack {
                    restored_version: snapshot.previous_version.clone(),
                    failed_version: snapshot.failed_version.clone(),
                    reason,
                };
                entry.last_rollback = Some(snapshot);
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        self.completed = true;
    }

    fn finish_err(mut self, reason: String) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.phase = UpdatePhase::Failed {
                    version: self.failed_version.clone(),
                    reason,
                };
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
        self.completed = true;
    }
}

impl Drop for RollbackGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let reason = RemoteUpdateError::Cancelled {
            machine: self.machine.clone(),
        }
        .to_string();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(key) = self.take_owned_slot(&mut state) {
                let entry = state
                    .statuses
                    .entry(key.clone())
                    .or_insert_with(|| RemoteUpdateStatus::idle(key));
                entry.phase = UpdatePhase::Failed {
                    version: self.failed_version.clone(),
                    reason,
                };
            }
        }
        persist_state_snapshot(&self.state, &self.persist_lock, self.state_path.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::{Barrier, Notify};

    fn sample_sha() -> String {
        "a".repeat(64)
    }

    fn sample_artifact(version: &str) -> StagedArtifact {
        StagedArtifact {
            version: version.into(),
            staged_path: PathBuf::from(format!("/opt/goat2/versions/{version}")),
            checksum_sha256: sample_sha(),
        }
    }

    #[test]
    fn canonical_identity_resolves_all_alias_forms_and_imports_pen_bindings() {
        let mut reg = MachineIdentityRegistry::new();
        let key = reg
            .register(MachineIdentityInput {
                device_id: Some("dev-mac-studio-01".into()),
                pen_node_id: Some("n_abc123".into()),
                name: Some("Mac-Studio".into()),
                tailscale_fqdn: Some("Mac-Studio.tail1234.ts.net.".into()),
                ips: vec!["100.64.0.5".into()],
                ssh_aliases: vec!["studio-ssh".into()],
            })
            .unwrap();
        assert_eq!(key.as_str(), "dev-mac-studio-01");

        for alias in [
            "dev-mac-studio-01",
            "n_abc123",
            "pen-n_abc123",
            "PEN-N_ABC123",
            "mac-studio",
            "Mac-Studio",
            "pen-mac-studio",
            "Mac-Studio.tail1234.ts.net.",
            "mac-studio.tail1234.ts.net",
            "100.64.0.5",
            "studio-ssh",
            "  pen-mac-studio  ",
        ] {
            assert_eq!(reg.resolve(alias), Some(key.clone()), "alias={alias}");
        }

        // Integration with pen_links::Bindings and MeshBinding (valid 26-char Pen node IDs).
        let pen_node_a = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let pen_node_b = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
        let bindings = crate::pen_links::Bindings::in_memory();
        bindings
            .check_and_bind("dev-mini-99", pen_node_a, "2026-12-01T00:00:00Z")
            .unwrap();
        assert_eq!(
            reg.resolve_with_bindings(&format!("pen-{pen_node_a}"), &bindings),
            Some(CanonicalMachineKey("dev-mini-99".into()))
        );
        assert_eq!(
            reg.resolve_with_bindings("dev-mini-99", &bindings),
            Some(CanonicalMachineKey("dev-mini-99".into()))
        );
        assert_eq!(
            reg.import_from_pen_bindings(&bindings, &[&format!("pen-{pen_node_a}")])
                .unwrap(),
            1
        );
        assert_eq!(
            reg.resolve(pen_node_a),
            Some(CanonicalMachineKey("dev-mini-99".into()))
        );

        let mesh_binding: MeshBinding = serde_json::from_value(serde_json::json!({
            "deviceId": "dev-linux-07",
            "penNodeId": pen_node_b,
            "firstSeenAt": "2026-12-01T00:00:00Z"
        }))
        .unwrap();
        let import_report = reg.import_mesh_bindings(&[mesh_binding]);
        assert_eq!(import_report.imported, 1);
        assert!(import_report.skipped_conflicts.is_empty());
        assert_eq!(
            reg.resolve(&format!("pen-{pen_node_b}")),
            Some(CanonicalMachineKey("dev-linux-07".into()))
        );

        // Two distinct machines sharing the same display name stay distinct and never abort import.
        let report = reg.import_pen_members(&[
            (
                "cccccccccccccccccccccccccc".into(),
                "dev-mbp-1".into(),
                "MacBook Pro".into(),
            ),
            (
                "dddddddddddddddddddddddddd".into(),
                "dev-mbp-2".into(),
                "MacBook Pro".into(),
            ),
            // Conflicting pen_node_id on a different device_id is skipped, not fatal to the batch.
            (
                "cccccccccccccccccccccccccc".into(),
                "dev-spoof".into(),
                "Spoof".into(),
            ),
            (
                "eeeeeeeeeeeeeeeeeeeeeeeeee".into(),
                "dev-after-conflict".into(),
                "Linux Box".into(),
            ),
        ]);
        assert_eq!(report.imported, 3);
        assert_eq!(report.skipped_conflicts.len(), 1);
        assert_eq!(report.skipped_conflicts[0].0, "dev-spoof");
        assert_eq!(
            reg.resolve("pen-eeeeeeeeeeeeeeeeeeeeeeeeee"),
            Some(CanonicalMachineKey("dev-after-conflict".into()))
        );
        assert_ne!(
            reg.resolve("dev-mbp-1"),
            reg.resolve("dev-mbp-2"),
            "shared display name must never merge distinct machines"
        );
    }

    #[test]
    fn registry_refuses_silently_merging_distinct_known_device_ids() {
        let mut reg = MachineIdentityRegistry::new();
        let a = reg
            .register(MachineIdentityInput {
                device_id: Some("dev-alpha".into()),
                pen_node_id: Some("n_alpha".into()),
                name: Some("macmini".into()),
                ips: vec!["100.64.0.10".into()],
                ..Default::default()
            })
            .unwrap();
        let b = reg
            .register(MachineIdentityInput {
                device_id: Some("dev-beta".into()),
                pen_node_id: Some("n_beta".into()),
                name: Some("studio".into()),
                ..Default::default()
            })
            .unwrap();

        // Attempting to claim dev-alpha's alias under dev-beta MUST fail without mutating.
        let err = reg
            .register(MachineIdentityInput {
                device_id: Some("dev-beta".into()),
                ssh_aliases: vec!["pen-macmini".into()],
                ..Default::default()
            })
            .unwrap_err();
        assert!(
            matches!(
                err,
                IdentityError::ConflictingDeviceId {
                    ref existing_device,
                    ref requested_device,
                    ..
                } if existing_device == "dev-alpha" && requested_device == "dev-beta"
            ),
            "{err:?}"
        );

        // Attempting an alias-only registration bridging dev-alpha and dev-beta MUST also fail.
        let bridge_err = reg
            .register(MachineIdentityInput {
                device_id: None,
                ssh_aliases: vec!["macmini".into(), "studio".into()],
                ..Default::default()
            })
            .unwrap_err();
        assert!(matches!(
            bridge_err,
            IdentityError::ConflictingDeviceId { .. }
        ));

        // Original mappings remain intact and uncorrupted.
        assert_eq!(reg.resolve("macmini"), Some(a));
        assert_eq!(reg.resolve("studio"), Some(b));
        assert_eq!(reg.resolve("100.64.0.10").unwrap().as_str(), "dev-alpha");
    }

    #[tokio::test]
    async fn single_flight_coalesces_concurrent_requests_across_different_aliases() {
        let coord = Arc::new(RemoteUpdateCoordinator::default());
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("dev-macmini".into()),
                pen_node_id: Some("n_123".into()),
                name: Some("macmini".into()),
                tailscale_fqdn: Some("macmini.tail9999.ts.net.".into()),
                ips: vec!["100.64.0.42".into()],
                ssh_aliases: vec!["macmini-ssh".into()],
            })
            .unwrap();

        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let transfer_runs = Arc::new(AtomicUsize::new(0));

        // Start leader on alias 1.
        let leader = {
            let coord = Arc::clone(&coord);
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            let transfer_runs = Arc::clone(&transfer_runs);
            tokio::spawn(async move {
                coord
                    .pre_stage("pen-macmini", "2.0.1", TransferMode::HostPush, move |_| {
                        let started = Arc::clone(&started);
                        let release = Arc::clone(&release);
                        let transfer_runs = Arc::clone(&transfer_runs);
                        async move {
                            transfer_runs.fetch_add(1, Ordering::SeqCst);
                            started.notify_one();
                            release.notified().await;
                            Ok(sample_artifact("2.0.1"))
                        }
                    })
                    .await
            })
        };

        started.notified().await;

        // Launch 3 concurrent followers via 3 OTHER aliases of the exact same physical machine.
        let follower_aliases = ["pen-n_123", "macmini.tail9999.ts.net.", "dev-macmini"];
        let mut followers = Vec::new();
        for alias in follower_aliases {
            let coord = Arc::clone(&coord);
            let transfer_runs = Arc::clone(&transfer_runs);
            followers.push(tokio::spawn(async move {
                coord
                    .pre_stage(alias, "2.0.1", TransferMode::HostPush, move |_| {
                        let transfer_runs = Arc::clone(&transfer_runs);
                        async move {
                            transfer_runs.fetch_add(1, Ordering::SeqCst);
                            Ok(sample_artifact("2.0.1"))
                        }
                    })
                    .await
            }));
        }

        // Wait deterministically until all 3 followers have coalesced onto the in-flight leader.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while coord
            .status("100.64.0.42")
            .is_none_or(|s| s.coalesced_requests < 3)
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "followers did not coalesce in time"
            );
            tokio::task::yield_now().await;
        }

        release.notify_waiters();

        let leader_res = leader.await.unwrap().unwrap();
        assert!(!leader_res.is_deduplicated());
        assert_eq!(leader_res.machine().as_str(), "dev-macmini");

        for handle in followers {
            let res = handle.await.unwrap().unwrap();
            assert!(res.is_deduplicated());
            assert_eq!(res.machine().as_str(), "dev-macmini");
            assert_eq!(res.artifact(), leader_res.artifact());
        }

        // Only ONE transfer ever ran across all 4 alias requests!
        assert_eq!(transfer_runs.load(Ordering::SeqCst), 1);
        let status = coord.status("macmini-ssh").unwrap();
        assert_eq!(status.coalesced_requests, 3);
        assert!(matches!(status.phase, UpdatePhase::PreStaged { .. }));
    }

    #[tokio::test]
    async fn status_snapshot_and_session_permits_never_block_during_active_updates() {
        let coord = Arc::new(RemoteUpdateCoordinator::new(NonZeroUsize::new(2).unwrap()));
        for id in ["host-a", "host-b", "host-c", "host-idle"] {
            coord
                .register_machine(MachineIdentityInput {
                    device_id: Some(id.into()),
                    ..Default::default()
                })
                .unwrap();
        }
        let entered = Arc::new(Barrier::new(4)); // 3 transfers + test task
        let release = Arc::new(Notify::new());

        let mut tasks = Vec::new();
        for (target, mode) in [
            ("host-a", TransferMode::HostPush),
            ("host-b", TransferMode::HostPush),
            ("host-c", TransferMode::RemoteSelfDownload),
        ] {
            let coord = Arc::clone(&coord);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            tasks.push(tokio::spawn(async move {
                coord
                    .pre_stage(target, "2.1.0", mode, move |_| {
                        let entered = Arc::clone(&entered);
                        let release = Arc::clone(&release);
                        async move {
                            entered.wait().await;
                            release.notified().await;
                            Ok(sample_artifact("2.1.0"))
                        }
                    })
                    .await
            }));
        }

        // All 3 updates are now paused mid-transfer (and host-push semaphore is 100% saturated).
        entered.wait().await;
        assert_eq!(coord.available_host_push_permits(), 0);
        assert!(coord.is_updating("host-a"));
        assert!(coord.is_updating("host-b"));
        assert!(coord.is_updating("host-c"));
        assert!(!coord.is_updating("host-idle"));

        // Reads, snapshots, and session permits complete synchronously & non-blocking!
        let snap = coord.snapshot();
        assert_eq!(snap.len(), 3);
        assert!(
            snap.iter()
                .all(|s| matches!(s.phase, UpdatePhase::Transferring { .. }))
        );

        let p_updating = coord.issue_session_permit("host-a").unwrap();
        assert!(p_updating.update_in_progress);
        assert!(matches!(p_updating.phase, UpdatePhase::Transferring { .. }));

        let p_idle = coord.issue_session_permit("host-idle").unwrap();
        assert!(!p_idle.update_in_progress);
        assert_eq!(p_idle.phase, UpdatePhase::Idle);
        assert_ne!(p_updating.session_id, p_idle.session_id);

        release.notify_waiters();
        for t in tasks {
            assert!(t.await.unwrap().is_ok());
        }
        assert!(!coord.is_updating("host-a"));
        assert_eq!(coord.available_host_push_permits(), 2);
    }

    #[tokio::test]
    async fn host_push_is_capped_at_2_while_remote_self_downloads_run_in_full_parallel() {
        let coord = Arc::new(RemoteUpdateCoordinator::new(NonZeroUsize::new(2).unwrap()));
        for i in 0..6 {
            coord
                .register_machine(MachineIdentityInput {
                    device_id: Some(format!("push-host-{i}")),
                    ..Default::default()
                })
                .unwrap();
            coord
                .register_machine(MachineIdentityInput {
                    device_id: Some(format!("self-dl-host-{i}")),
                    ..Default::default()
                })
                .unwrap();
        }

        // Part 1: 6 concurrent HostPush transfers to 6 distinct machines NEVER exceed cap 2.
        let gate = Arc::new(Notify::new());
        let first_two = Arc::new(Barrier::new(3)); // 2 active pushes + test
        let first_two_taken = Arc::new(AtomicUsize::new(0));

        let mut push_tasks = Vec::new();
        for i in 0..6 {
            let coord = Arc::clone(&coord);
            let gate = Arc::clone(&gate);
            let first_two = Arc::clone(&first_two);
            let first_two_taken = Arc::clone(&first_two_taken);
            push_tasks.push(tokio::spawn(async move {
                let name = format!("push-host-{i}");
                coord
                    .pre_stage(&name, "2.2.0", TransferMode::HostPush, move |_| {
                        let gate = Arc::clone(&gate);
                        let first_two = Arc::clone(&first_two);
                        let first_two_taken = Arc::clone(&first_two_taken);
                        async move {
                            let idx = first_two_taken.fetch_add(1, Ordering::SeqCst);
                            if idx < 2 {
                                first_two.wait().await;
                                gate.notified().await;
                            } else {
                                tokio::task::yield_now().await;
                            }
                            Ok(sample_artifact("2.2.0"))
                        }
                    })
                    .await
            }));
        }

        // Wait until the first 2 HostPush transfers saturate the semaphore.
        first_two.wait().await;
        assert_eq!(coord.active_host_pushes(), 2);
        assert_eq!(coord.available_host_push_permits(), 0);

        // Part 2: WHILE both HostPush slots are 100% saturated, launch 6 concurrent
        // RemoteSelfDownload transfers synchronized on a 6-way Barrier. All 6 MUST run
        // simultaneously (otherwise the 6-way barrier would deadlock).
        let self_dl_barrier = Arc::new(Barrier::new(6));
        let mut self_dl_tasks = Vec::new();
        for i in 0..6 {
            let coord = Arc::clone(&coord);
            let self_dl_barrier = Arc::clone(&self_dl_barrier);
            self_dl_tasks.push(tokio::spawn(async move {
                let name = format!("self-dl-host-{i}");
                coord
                    .pre_stage(
                        &name,
                        "2.2.0",
                        TransferMode::RemoteSelfDownload,
                        move |_| {
                            let self_dl_barrier = Arc::clone(&self_dl_barrier);
                            async move {
                                self_dl_barrier.wait().await;
                                Ok(sample_artifact("2.2.0"))
                            }
                        },
                    )
                    .await
            }));
        }

        for t in self_dl_tasks {
            assert!(t.await.unwrap().is_ok());
        }
        assert_eq!(coord.max_self_downloads_observed(), 6);
        assert_eq!(coord.active_self_downloads(), 0);

        // Now release the saturated HostPush transfers so all 6 complete.
        gate.notify_waiters();
        for t in push_tasks {
            assert!(t.await.unwrap().is_ok());
        }

        assert_eq!(coord.max_host_pushes_observed(), 2);
        assert_eq!(coord.active_host_pushes(), 0);
        assert_eq!(coord.available_host_push_permits(), 2);
    }

    #[tokio::test]
    async fn cancelling_or_failing_host_push_immediately_releases_permit_and_in_flight_slot() {
        let coord = Arc::new(RemoteUpdateCoordinator::new(NonZeroUsize::new(2).unwrap()));
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("node-cancel".into()),
                pen_node_id: Some("node-cancel".into()),
                ..Default::default()
            })
            .unwrap();
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("node-fail".into()),
                ..Default::default()
            })
            .unwrap();
        let entered = Arc::new(Barrier::new(3)); // 2 leaders + test
        let fail_now = Arc::new(Notify::new());

        // Leader 1 will be aborted mid-transfer.
        let leader1 = {
            let coord = Arc::clone(&coord);
            let entered = Arc::clone(&entered);
            tokio::spawn(async move {
                coord
                    .pre_stage("node-cancel", "2.3.0", TransferMode::HostPush, move |_| {
                        let entered = Arc::clone(&entered);
                        async move {
                            entered.wait().await;
                            std::future::pending::<Result<StagedArtifact, String>>().await
                        }
                    })
                    .await
            })
        };

        // Leader 2 will return an error mid-transfer.
        let leader2 = {
            let coord = Arc::clone(&coord);
            let entered = Arc::clone(&entered);
            let fail_now = Arc::clone(&fail_now);
            tokio::spawn(async move {
                coord
                    .pre_stage("node-fail", "2.3.0", TransferMode::HostPush, move |_| {
                        let entered = Arc::clone(&entered);
                        let fail_now = Arc::clone(&fail_now);
                        async move {
                            entered.wait().await;
                            fail_now.notified().await;
                            Err("ssh pipe reset".into())
                        }
                    })
                    .await
            })
        };

        entered.wait().await;
        assert_eq!(coord.available_host_push_permits(), 0);

        // Attach a coalesced follower onto node-cancel before aborting leader 1.
        let follower = {
            let coord = Arc::clone(&coord);
            tokio::spawn(async move {
                coord
                    .pre_stage(
                        "pen-node-cancel",
                        "2.3.0",
                        TransferMode::HostPush,
                        |_| async { Ok(sample_artifact("2.3.0")) },
                    )
                    .await
            })
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while coord
            .status("node-cancel")
            .is_none_or(|s| s.coalesced_requests < 1)
        {
            assert!(tokio::time::Instant::now() < deadline);
            tokio::task::yield_now().await;
        }

        // Cancel leader 1 and fail leader 2.
        leader1.abort();
        let _ = leader1.await;
        fail_now.notify_one();
        let l2_err = leader2.await.unwrap().unwrap_err();
        assert!(matches!(l2_err, RemoteUpdateError::TransferFailed { .. }));

        // Coalesced follower wakes immediately with Cancelled (never hangs!).
        let f_err = follower.await.unwrap().unwrap_err();
        assert!(matches!(f_err, RemoteUpdateError::Cancelled { .. }));

        // Both permits and both in-flight slots were released cleanly!
        assert_eq!(coord.active_host_pushes(), 0);
        assert_eq!(coord.available_host_push_permits(), 2);
        assert!(!coord.is_updating("node-cancel"));
        assert!(!coord.is_updating("node-fail"));

        // Future updates on both machines succeed immediately without being wedged.
        for target in ["node-cancel", "node-fail"] {
            let res = coord
                .pre_stage(target, "2.3.0", TransferMode::HostPush, |_| async {
                    Ok(sample_artifact("2.3.0"))
                })
                .await
                .unwrap();
            assert!(!res.is_deduplicated());
        }
    }

    #[tokio::test]
    async fn two_phase_pre_stage_then_apply_restart_validates_and_preserves_staged_on_failure() {
        let coord = Arc::new(RemoteUpdateCoordinator::default());
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("dev-prod-1".into()),
                pen_node_id: Some("n_prod1".into()),
                name: Some("prod-box".into()),
                ..Default::default()
            })
            .unwrap();

        // 1. Restart before pre-stage is refused.
        let err = coord
            .apply_staged_restart("pen-prod-box", "3.0.0", |_, _| async { Ok(()) })
            .await
            .unwrap_err();
        assert!(matches!(err, RemoteUpdateError::NotPreStaged { .. }));

        // 2. Pre-stage with invalid checksum is rejected and leaves no staged artifact.
        let bad = coord
            .pre_stage(
                "pen-prod-box",
                "3.0.0",
                TransferMode::RemoteSelfDownload,
                |_| async {
                    Ok(StagedArtifact {
                        version: "3.0.0".into(),
                        staged_path: PathBuf::from("/opt/goat2/versions/3.0.0"),
                        checksum_sha256: "not-a-sha256".into(),
                    })
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(bad, RemoteUpdateError::InvalidArtifact(_)));
        assert!(coord.status("dev-prod-1").unwrap().staged.is_none());

        // 3. Valid pre-stage stores verified staged artifact without restarting.
        let staged = coord
            .pre_stage(
                "pen-prod-box",
                "3.0.0",
                TransferMode::RemoteSelfDownload,
                |_| async { Ok(sample_artifact("3.0.0")) },
            )
            .await
            .unwrap();
        assert_eq!(staged.machine().as_str(), "dev-prod-1");
        let st = coord.status("dev-prod-1").unwrap();
        assert!(matches!(
            st.phase,
            UpdatePhase::PreStaged { ref version, .. } if version == "3.0.0"
        ));
        assert!(st.active_version.is_none());

        // 4. Restart with mismatched expected version is refused without touching staged artifact.
        let mismatch = coord
            .apply_staged_restart("pen-n_prod1", "3.0.1", |_, _| async {
                panic!("restart hook must not run on version mismatch")
            })
            .await
            .unwrap_err();
        assert!(matches!(
            mismatch,
            RemoteUpdateError::VersionMismatch {
                ref expected,
                ref staged,
                ..
            } if expected == "3.0.1" && staged == "3.0.0"
        ));

        // 5. Failing restart records Failed phase while preserving staged artifact for retry.
        let restart_fail = coord
            .apply_staged_restart("pen-n_prod1", "3.0.0", |_, _| async {
                Err("systemd unit busy".into())
            })
            .await
            .unwrap_err();
        assert!(matches!(
            restart_fail,
            RemoteUpdateError::RestartFailed { .. }
        ));
        let after_fail = coord.status("dev-prod-1").unwrap();
        assert!(matches!(after_fail.phase, UpdatePhase::Failed { .. }));
        assert_eq!(after_fail.staged, Some(sample_artifact("3.0.0")));

        // 6. Retrying restart via another alias applies the preserved staged artifact with no re-transfer.
        let applied = coord
            .apply_staged_restart("dev-prod-1", "3.0.0", |machine, artifact| async move {
                assert_eq!(machine.as_str(), "dev-prod-1");
                assert_eq!(artifact, sample_artifact("3.0.0"));
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(
            applied,
            ApplyOutcome::Applied {
                machine: CanonicalMachineKey("dev-prod-1".into()),
                version: "3.0.0".into(),
            }
        );
        let final_status = coord.status("pen-prod-box").unwrap();
        assert_eq!(
            final_status.phase,
            UpdatePhase::Applied {
                version: "3.0.0".into()
            }
        );
        assert_eq!(final_status.active_version.as_deref(), Some("3.0.0"));
        assert!(final_status.staged.is_none());
    }

    #[tokio::test]
    async fn pre_stage_rejects_conflicting_version_while_another_version_is_in_flight() {
        let coord = Arc::new(RemoteUpdateCoordinator::default());
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("dev-ver-1".into()),
                pen_node_id: Some("n_ver1".into()),
                name: Some("ver-box".into()),
                ..Default::default()
            })
            .unwrap();

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let leader = {
            let coord = Arc::clone(&coord);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            tokio::spawn(async move {
                coord
                    .pre_stage(
                        "pen-ver-box",
                        "4.0.0",
                        TransferMode::RemoteSelfDownload,
                        |_| async move {
                            entered.notify_one();
                            release.notified().await;
                            Ok(sample_artifact("4.0.0"))
                        },
                    )
                    .await
            })
        };

        entered.notified().await;

        // Requesting a DIFFERENT version via another alias must NOT coalesce onto 4.0.0.
        let err = coord
            .pre_stage(
                "pen-n_ver1",
                "4.1.0",
                TransferMode::RemoteSelfDownload,
                |_| async { panic!("conflicting version transfer must not run") },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            RemoteUpdateError::OperationInProgress { ref machine } if machine.as_str() == "dev-ver-1"
        ));

        release.notify_one();
        let staged = leader.await.unwrap().unwrap();
        assert_eq!(staged.artifact().version, "4.0.0");
    }

    #[tokio::test]
    async fn unregistered_targets_are_refused_and_concurrent_in_flight_merges_never_clobber_slots()
    {
        let coord = Arc::new(RemoteUpdateCoordinator::default());

        // Unregistered target fails closed with UnknownTarget (no ad-hoc dedupe bypass).
        let unknown = coord
            .pre_stage(
                "unregistered-host.tail1234.ts.net",
                "5.0.0",
                TransferMode::RemoteSelfDownload,
                |_| async { panic!("unregistered host must not start transfer") },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            unknown,
            RemoteUpdateError::Identity(IdentityError::UnknownTarget { .. })
        ));

        // Register two separate entries: one by SSH alias only, one by device_id.
        coord
            .register_machine(MachineIdentityInput {
                ssh_aliases: vec!["mini-ssh".into()],
                ..Default::default()
            })
            .unwrap();
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("dev-1".into()),
                ..Default::default()
            })
            .unwrap();

        let entered = Arc::new(Barrier::new(3));
        let release_op1 = Arc::new(Notify::new());
        let release_op2 = Arc::new(Notify::new());

        let op1 = {
            let coord = Arc::clone(&coord);
            let entered = Arc::clone(&entered);
            let release_op1 = Arc::clone(&release_op1);
            tokio::spawn(async move {
                coord
                    .pre_stage(
                        "mini-ssh",
                        "5.0.0",
                        TransferMode::RemoteSelfDownload,
                        |_| async move {
                            entered.wait().await;
                            release_op1.notified().await;
                            Ok(sample_artifact("5.0.0"))
                        },
                    )
                    .await
            })
        };
        let op2 = {
            let coord = Arc::clone(&coord);
            let entered = Arc::clone(&entered);
            let release_op2 = Arc::clone(&release_op2);
            tokio::spawn(async move {
                coord
                    .pre_stage(
                        "dev-1",
                        "5.1.0",
                        TransferMode::RemoteSelfDownload,
                        |_| async move {
                            entered.wait().await;
                            release_op2.notified().await;
                            Ok(sample_artifact("5.1.0"))
                        },
                    )
                    .await
            })
        };

        entered.wait().await;

        // Attempting to merge mini-ssh into dev-1 while BOTH have active in-flight ops MUST fail.
        let merge_err = coord
            .register_machine(MachineIdentityInput {
                device_id: Some("dev-1".into()),
                ssh_aliases: vec!["mini-ssh".into()],
                ..Default::default()
            })
            .unwrap_err();
        assert!(matches!(
            merge_err,
            IdentityError::MergeWhileInFlight { .. }
        ));

        // Finishing op1 leaves op2's in-flight slot and status completely intact.
        release_op1.notify_one();
        assert!(op1.await.unwrap().is_ok());
        assert!(coord.is_updating("dev-1"));
        assert!(!coord.is_updating("mini-ssh"));
        assert!(matches!(
            coord.status("dev-1").unwrap().phase,
            UpdatePhase::Transferring { ref version, .. } if version == "5.1.0"
        ));

        release_op2.notify_one();
        assert!(op2.await.unwrap().is_ok());
        assert!(!coord.is_updating("dev-1"));
        assert_eq!(
            coord.status("dev-1").unwrap().staged.unwrap().version,
            "5.1.0"
        );
    }

    #[tokio::test]
    async fn atomic_rollback_guard_executes_under_single_flight_lock_and_surfaces_failures() {
        let coord = Arc::new(RemoteUpdateCoordinator::default());
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("dev-rb-guard".into()),
                name: Some("rb-box".into()),
                ..Default::default()
            })
            .unwrap();
        coord.set_active_version("dev-rb-guard", "1.0.0").unwrap();
        coord
            .pre_stage(
                "rb-box",
                "1.1.0",
                TransferMode::RemoteSelfDownload,
                |_| async { Ok(sample_artifact("1.1.0")) },
            )
            .await
            .unwrap();

        let rollback_entered = Arc::new(Notify::new());
        let rollback_release = Arc::new(Notify::new());
        let coord_clone = Arc::clone(&coord);
        let entered_clone = Arc::clone(&rollback_entered);
        let release_clone = Arc::clone(&rollback_release);

        let task = tokio::spawn(async move {
            coord_clone
                .apply_staged_restart_with_rollback(
                    "rb-box",
                    "1.1.0",
                    |_m, _a| async { Ok(()) },
                    |_m, _a| async { Err("post-restart check failed".into()) },
                    move |_m, snap| {
                        let entered = Arc::clone(&entered_clone);
                        let release = Arc::clone(&release_clone);
                        async move {
                            assert_eq!(snap.previous_version.as_deref(), Some("1.0.0"));
                            assert_eq!(snap.failed_version.as_deref(), Some("1.1.0"));
                            entered.notify_one();
                            release.notified().await;
                            Ok(())
                        }
                    },
                )
                .await
        });

        rollback_entered.notified().await;
        // While rollback is running, phase is RollingBack and single-flight lock rejects concurrent ops.
        assert!(coord.is_updating("dev-rb-guard"));
        assert!(matches!(
            coord.status("dev-rb-guard").unwrap().phase,
            UpdatePhase::RollingBack { .. }
        ));
        let conflict = coord
            .rollback("rb-box", "concurrent", |_, _| async { Ok(()) })
            .await
            .unwrap_err();
        assert!(matches!(
            conflict,
            RemoteUpdateError::OperationInProgress { .. }
        ));

        rollback_release.notify_one();
        let err = task.await.unwrap().unwrap_err();
        assert!(matches!(
            err,
            RemoteUpdateError::RestartRolledBack {
                ref version,
                restored_version: Some(ref prev),
                ..
            } if version == "1.1.0" && prev == "1.0.0"
        ));
        assert!(!coord.is_updating("dev-rb-guard"));
        let status = coord.status("dev-rb-guard").unwrap();
        assert_eq!(status.active_version.as_deref(), Some("1.0.0"));
        assert!(matches!(
            status.phase,
            UpdatePhase::RolledBack {
                restored_version: Some(ref prev),
                ..
            } if prev == "1.0.0"
        ));
        assert!(status.last_rollback.is_some());

        // Unknown target rollback is refused
        let unknown = coord
            .rollback("does-not-exist", "test", |_, _| async { Ok(()) })
            .await
            .unwrap_err();
        assert!(matches!(
            unknown,
            RemoteUpdateError::Identity(IdentityError::UnknownTarget { .. })
        ));
    }

    #[tokio::test]
    async fn dropping_caller_future_mid_restart_still_completes_atomic_rollback_and_blocks_repeat_rollback()
     {
        let coord = Arc::new(RemoteUpdateCoordinator::default());
        coord
            .register_machine(MachineIdentityInput {
                device_id: Some("dev-cancel-rb".into()),
                ..Default::default()
            })
            .unwrap();
        coord.set_active_version("dev-cancel-rb", "1.0.0").unwrap();
        coord
            .pre_stage(
                "dev-cancel-rb",
                "2.0.0",
                TransferMode::RemoteSelfDownload,
                |_| async { Ok(sample_artifact("2.0.0")) },
            )
            .await
            .unwrap();

        let rollback_entered = Arc::new(Notify::new());
        let rollback_release = Arc::new(Notify::new());
        let rollback_finished = Arc::new(Notify::new());

        {
            let coord_clone = Arc::clone(&coord);
            let entered = Arc::clone(&rollback_entered);
            let release = Arc::clone(&rollback_release);
            let finished = Arc::clone(&rollback_finished);
            let req_task = tokio::spawn(async move {
                let _ = coord_clone
                    .apply_staged_restart_with_rollback(
                        "dev-cancel-rb",
                        "2.0.0",
                        |_, _| async { Err("restart boom".into()) },
                        |_, _| async { Ok(()) },
                        move |_, _| async move {
                            entered.notify_one();
                            release.notified().await;
                            finished.notify_one();
                            Ok(())
                        },
                    )
                    .await;
            });

            rollback_entered.notified().await;
            // Drop/abort the caller request task mid-rollback (simulating client disconnect).
            req_task.abort();
            let _ = req_task.await;
        }

        // Detached rollback task MUST still run to completion once released.
        rollback_release.notify_one();
        rollback_finished.notified().await;
        for _ in 0..500 {
            if !coord.is_updating("dev-cancel-rb") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!coord.is_updating("dev-cancel-rb"));
        let status = coord.status("dev-cancel-rb").unwrap();
        assert_eq!(status.active_version.as_deref(), Some("1.0.0"));
        assert!(matches!(status.phase, UpdatePhase::RolledBack { .. }));

        // Now apply cleanly to 2.0.0, run explicit rollback once, and verify a second rollback
        // returns NothingToRollback instead of blindly re-running.
        coord
            .apply_staged_restart("dev-cancel-rb", "2.0.0", |_, _| async { Ok(()) })
            .await
            .unwrap();
        assert_eq!(
            coord
                .status("dev-cancel-rb")
                .unwrap()
                .previous_version
                .as_deref(),
            Some("1.0.0")
        );
        let rb_calls = Arc::new(AtomicUsize::new(0));
        let rb_calls_c = Arc::clone(&rb_calls);
        let outcome = coord
            .rollback("dev-cancel-rb", "manual rollback", move |_, _| async move {
                rb_calls_c.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            RollbackOutcome::RolledBack {
                restored_version: Some(ref v),
                ..
            } if v == "1.0.0"
        ));
        assert_eq!(rb_calls.load(Ordering::SeqCst), 1);

        let rb_calls_c2 = Arc::clone(&rb_calls);
        let second = coord
            .rollback(
                "dev-cancel-rb",
                "duplicate rollback",
                move |_, _| async move {
                    rb_calls_c2.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            second,
            RemoteUpdateError::NothingToRollback { .. }
        ));
        assert_eq!(rb_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn persisted_state_survives_coordinator_restart_and_enables_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("remote-update-state.json");
        let cap = NonZeroUsize::new(2).unwrap();

        {
            let coord = RemoteUpdateCoordinator::open(state_path.clone(), cap);
            coord
                .register_machine(MachineIdentityInput {
                    device_id: Some("dev-persist-1".into()),
                    name: Some("persist-box".into()),
                    ..Default::default()
                })
                .unwrap();
            coord.set_active_version("persist-box", "1.0.0").unwrap();
            coord
                .pre_stage(
                    "persist-box",
                    "1.1.0",
                    TransferMode::RemoteSelfDownload,
                    |_| async { Ok(sample_artifact("1.1.0")) },
                )
                .await
                .unwrap();
            coord
                .apply_staged_restart("persist-box", "1.1.0", |_, _| async { Ok(()) })
                .await
                .unwrap();
        }

        // Simulate host restart by opening a fresh coordinator from the same state file.
        let reloaded = RemoteUpdateCoordinator::open(state_path.clone(), cap);
        let status = reloaded.status("persist-box").unwrap();
        assert_eq!(status.machine.as_str(), "dev-persist-1");
        assert_eq!(status.active_version.as_deref(), Some("1.1.0"));
        assert_eq!(status.previous_version.as_deref(), Some("1.0.0"));

        // Rollback succeeds after restart using the persisted previous_version.
        let outcome = reloaded
            .rollback(
                "persist-box",
                "post-restart rollback",
                |_, snap| async move {
                    assert_eq!(snap.previous_version.as_deref(), Some("1.0.0"));
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            RollbackOutcome::RolledBack {
                restored_version: Some(ref v),
                ..
            } if v == "1.0.0"
        ));

        // Reopen once more and confirm RolledBack + last_rollback persisted and previous_version cleared.
        let reloaded2 = RemoteUpdateCoordinator::open(state_path, cap);
        let status2 = reloaded2.status("dev-persist-1").unwrap();
        assert_eq!(status2.active_version.as_deref(), Some("1.0.0"));
        assert_eq!(status2.previous_version, None);
        assert!(status2.last_rollback.is_some());
        assert!(matches!(status2.phase, UpdatePhase::RolledBack { .. }));
    }
}
