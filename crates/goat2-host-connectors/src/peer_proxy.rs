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

use std::collections::VecDeque;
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

/// Bounded 16-slot LRU pool isolating remote MCP sessions by `(connector_id, account_id, scope_fingerprint)`.
#[derive(Default)]
pub struct PeerMcpProxyPool {
    slots: Mutex<VecDeque<PoolSlot>>,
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
