//! Pen 2 Cross-Machine External MCP Proxy Pool (`PeerMcpProxyPool`).
//!
//! Security & operational invariants (Gate D-1 P1-6):
//! - Bounded to 16 LRU slots, 10-minute idle eviction, 256 tools cap, 16 MiB request/response cap.
//! - Slot keys strictly isolate `(connector_id, account_id, scope_fingerprint)` so sessions NEVER
//!   leak across account or permission boundaries.
//! - Immediate slot eviction on credential or scope revocation (`evict_connector`, `evict_account`).
//! - Ambiguous machine guard: omitting `machine_id` when 2+ reachable machines provide the same
//!   connector fails closed with `ambiguous_machine` + candidate list.
//! - Explicit offline machine fails closed with `machine_unreachable` (zero automatic failover to
//!   another machine or public fallback).
//! - Zero raw tokens, client secrets, or host internal env cross Pen 2.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Maximum concurrent remote MCP proxy slots on one executing host.
pub const MAX_PROXY_SLOTS: usize = 16;
/// Idle timeout before a proxy slot is reaped (10 minutes).
pub const PROXY_SLOT_IDLE_MS: i64 = 10 * 60 * 1000;
/// Maximum tool descriptors allowed from one proxied MCP server.
pub const MAX_PROXIED_TOOLS: usize = 256;
/// Maximum JSON-RPC request or response body size over Pen 2 proxy (16 MiB).
pub const MAX_PROXY_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Isolation key for a pooled remote MCP session slot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProxySlotKey {
    pub connector_id: String,
    pub account_id: String,
    pub scope_fingerprint: String,
}

/// Errors produced by proxy routing / pool admission.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PeerProxyError {
    #[error(
        "ambiguous_machine: connector '{connector_id}' is available on multiple machines: {candidates:?}"
    )]
    AmbiguousMachine {
        connector_id: String,
        candidates: Vec<String>,
    },
    #[error(
        "machine_unreachable: target machine '{machine_id}' is offline (fail-closed, no failover)"
    )]
    MachineUnreachable { machine_id: String },
    #[error("remote_outdated: target machine '{machine_id}' does not advertise remote_mcp.proxy/1")]
    RemoteOutdated { machine_id: String },
    #[error("payload_too_large: payload exceeds {MAX_PROXY_PAYLOAD_BYTES} bytes")]
    PayloadTooLarge,
    #[error("too_many_tools: server advertised {count} tools (cap {MAX_PROXIED_TOOLS})")]
    TooManyTools { count: usize },
}

/// Target machine resolution for a connector call (never silently fails over when explicit).
pub fn resolve_target_machine(
    connector_id: &str,
    explicit_machine_id: Option<&str>,
    reachable_machines_with_connector: &[String],
    machine_supports_proxy: impl Fn(&str) -> bool,
) -> Result<String, PeerProxyError> {
    if let Some(target) = explicit_machine_id {
        if !reachable_machines_with_connector
            .iter()
            .any(|m| m == target)
        {
            return Err(PeerProxyError::MachineUnreachable {
                machine_id: target.to_owned(),
            });
        }
        if !machine_supports_proxy(target) {
            return Err(PeerProxyError::RemoteOutdated {
                machine_id: target.to_owned(),
            });
        }
        return Ok(target.to_owned());
    }
    match reachable_machines_with_connector {
        [] => Err(PeerProxyError::MachineUnreachable {
            machine_id: "none".to_owned(),
        }),
        [only] => {
            if !machine_supports_proxy(only) {
                return Err(PeerProxyError::RemoteOutdated {
                    machine_id: only.clone(),
                });
            }
            Ok(only.clone())
        }
        many => {
            let mut candidates = many.to_vec();
            candidates.sort();
            Err(PeerProxyError::AmbiguousMachine {
                connector_id: connector_id.to_owned(),
                candidates,
            })
        }
    }
}

/// Validates request/response payload byte size and advertised tool count caps.
pub fn validate_proxy_payload_and_tools(
    payload_bytes: usize,
    tool_count: Option<usize>,
) -> Result<(), PeerProxyError> {
    if payload_bytes > MAX_PROXY_PAYLOAD_BYTES {
        return Err(PeerProxyError::PayloadTooLarge);
    }
    if let Some(count) = tool_count
        && count > MAX_PROXIED_TOOLS
    {
        return Err(PeerProxyError::TooManyTools { count });
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct PoolSlot {
    key: ProxySlotKey,
    last_used_ms: i64,
    tool_count: usize,
}

/// Bounded 16-slot LRU pool isolating remote MCP sessions by `(connector_id, account_id, scope_fingerprint)`
/// plus a host-authoritative, disk-persisted peer-to-bot authorization table (`bot_id -> allowed peer node IDs`).
#[derive(Default)]
pub struct PeerMcpProxyPool {
    slots: Mutex<VecDeque<PoolSlot>>,
    bindings_path: Option<PathBuf>,
    peer_bot_bindings: Mutex<BTreeMap<String, BTreeSet<String>>>,
    corrupt_bindings: Mutex<bool>,
}

impl PeerMcpProxyPool {
    /// Opens (or initializes) `<data_dir>/connector_peer_bot_bindings.json` (kept strictly outside
    /// `<data_dir>/connectors/` so `ConnectorRegistry::open` never treats it as a connector manifest).
    /// Missing file starts empty (fail-closed: no peer authorized until explicitly bound).
    /// Corrupt/unreadable file marks `corrupt_bindings = true` and fails closed for all peer calls.
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("connector_peer_bot_bindings.json");
        let (bindings, corrupt) = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<BTreeMap<String, BTreeSet<String>>>(&bytes)
            {
                Ok(map) => (map, false),
                Err(_) => (BTreeMap::new(), true),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (BTreeMap::new(), false),
            Err(_) => (BTreeMap::new(), true),
        };
        Self {
            slots: Mutex::new(VecDeque::new()),
            bindings_path: Some(path),
            peer_bot_bindings: Mutex::new(bindings),
            corrupt_bindings: Mutex::new(corrupt),
        }
    }

    /// Validates peer node IDs without mutating state.
    pub fn validate_peer_node_ids(peer_node_ids: &[String]) -> Result<BTreeSet<String>, String> {
        let mut next_peers = BTreeSet::new();
        for raw in peer_node_ids {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_whitespace)
            {
                return Err(format!("invalid peer node id: '{raw}'"));
            }
            next_peers.insert(trimmed.to_owned());
        }
        Ok(next_peers)
    }

    /// Replaces the authorized peer node IDs for `bot_id`, persisting atomically BEFORE updating
    /// in-memory state. Empty slice revokes all remote peers for `bot_id`.
    pub fn set_bot_authorized_peers(
        &self,
        bot_id: &str,
        peer_node_ids: &[String],
    ) -> Result<(), String> {
        let next_peers = Self::validate_peer_node_ids(peer_node_ids)?;
        let mut guard = self
            .peer_bot_bindings
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut next_map = guard.clone();
        if next_peers.is_empty() {
            next_map.remove(bot_id);
        } else {
            next_map.insert(bot_id.to_owned(), next_peers);
        }
        if let Some(path) = &self.bindings_path {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let data = serde_json::to_vec_pretty(&next_map).map_err(|e| e.to_string())?;
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        }
        *guard = next_map;
        *self
            .corrupt_bindings
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = false;
        Ok(())
    }

    /// Returns `true` ONLY if the authenticated `peer_node_id` is explicitly authorized on this
    /// executing host to invoke remote connectors on behalf of `bot_id`.
    pub fn is_peer_authorized_for_bot(&self, peer_node_id: &str, bot_id: &str) -> bool {
        if *self
            .corrupt_bindings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            return false;
        }
        let trimmed = peer_node_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        let guard = self
            .peer_bot_bindings
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(bot_id)
            .is_some_and(|allowed| allowed.contains(trimmed))
    }
}

impl PeerMcpProxyPool {
    /// Touches or allocates an isolated slot, reaping idle (>10m) entries and evicting LRU above 16.
    pub fn acquire_slot(
        &self,
        key: ProxySlotKey,
        tool_count: usize,
        now_ms: i64,
    ) -> Result<usize, PeerProxyError> {
        validate_proxy_payload_and_tools(0, Some(tool_count))?;
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|s| now_ms.saturating_sub(s.last_used_ms) < PROXY_SLOT_IDLE_MS);
        if let Some(pos) = guard.iter().position(|s| s.key == key) {
            if let Some(mut slot) = guard.remove(pos) {
                slot.last_used_ms = now_ms;
                slot.tool_count = tool_count;
                guard.push_back(slot);
            }
            return Ok(guard.len());
        }
        while guard.len() >= MAX_PROXY_SLOTS {
            guard.pop_front();
        }
        guard.push_back(PoolSlot {
            key,
            last_used_ms: now_ms,
            tool_count,
        });
        Ok(guard.len())
    }

    /// Immediately evicts every slot for `connector_id` (e.g. on revoke, disable, or restart).
    pub fn evict_connector(&self, connector_id: &str) -> usize {
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.len();
        guard.retain(|s| s.key.connector_id != connector_id);
        before.saturating_sub(guard.len())
    }

    /// Immediately evicts every slot for `(connector_id, account_id)` on single-account revoke.
    pub fn evict_account(&self, connector_id: &str, account_id: &str) -> usize {
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.len();
        guard.retain(|s| !(s.key.connector_id == connector_id && s.key.account_id == account_id));
        before.saturating_sub(guard.len())
    }

    /// Current live slot count (after reaping idle slots).
    pub fn active_count(&self, now_ms: i64) -> usize {
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|s| now_ms.saturating_sub(s.last_used_ms) < PROXY_SLOT_IDLE_MS);
        guard.len()
    }

    /// Returns whether a specific isolated key is currently pooled.
    pub fn contains_key(&self, key: &ProxySlotKey, now_ms: i64) -> bool {
        let mut guard = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|s| now_ms.saturating_sub(s.last_used_ms) < PROXY_SLOT_IDLE_MS);
        guard.iter().any(|s| &s.key == key)
    }
}
