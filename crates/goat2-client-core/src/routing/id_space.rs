//! Canonical GOAT 2 ID-space validation and remote thread ID parsing.
//!
//! Keeps host environment IDs (`MachineRef.nodeId` / `thisMachine.nodeId` / `PhoneHello.environmentId`)
//! strictly disjoint from Pen transport node IDs (26-char lowercase RFC 4648 base32 from QR codes),
//! fixing `P0-01`, `P0-02`, `P0-04`, `P0-19`, and `P1-14`/`P1-15`.

use crate::indexes::{
    decode_remote_machine_thread_id, encode_remote_machine_thread_id, js_trim,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Exact character length of a Pen 2 transport node ID (lowercase RFC 4648 base32).
pub const PEN_NODE_ID_LEN: usize = 26;

/// Maximum length of a host `MachineRef.nodeId` / `environmentId` (`crates/goat2-contracts/src/machine.rs`).
pub const MAX_HOST_ENV_ID_LEN: usize = 256;

/// Maximum length of a `MachineRef.name` in UTF-16 code units (`crates/goat2-contracts/src/machine.rs`).
pub const MAX_MACHINE_NAME_UTF16: usize = 256;

/// Errors raised when validating mobile routing identities, targets, or Pool Hub ownership.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RoutingError {
    #[error("invalid host environment id")]
    InvalidHostEnvironmentId,
    #[error("pen transport node id cannot be used where a host environment id is required")]
    ConflatedPenNodeId,
    #[error("invalid pen node id (expected 26 lowercase base32 chars a-z, 2-7)")]
    InvalidPenNodeId,
    #[error("invalid machine display name")]
    InvalidMachineName,
    #[error("invalid pool owner state: {reason}")]
    InvalidPoolOwner { reason: String },
    #[error("pool owner for host is not ready (phase: {phase})")]
    PoolOwnerNotReady { phase: String },
    #[error("invalid HTTP route path")]
    InvalidRoutePath,
    #[error("no directly paired host or fleet hub can reach target environment")]
    NoReachableTransport,
    #[error("route does not support ?machine= peer proxying")]
    RouteNotProxyable,
}

/// Returns `true` iff `raw` is a valid 26-char lowercase RFC 4648 base32 Pen transport node ID
/// (`^[a-z2-7]{26}$`), matching `packages/goat2-client/fixtures/golden/pen-node-id.json` and
/// `crates/goat2-contracts/src/machine.rs::valid_pen_node`.
pub fn is_valid_pen_node_id(raw: &str) -> bool {
    raw.len() == PEN_NODE_ID_LEN
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// Returns `true` iff `raw` satisfies `crates/goat2-contracts/src/machine.rs::valid_id`
/// (`^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$`).
pub fn is_valid_machine_wire_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_HOST_ENV_ID_LEN
        && raw
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')))
}

/// Returns `true` iff `raw` is a valid host `environmentId` / `MachineRef.nodeId` AND is NOT a
/// 26-char lowercase base32 `PenNodeId`.
pub fn is_valid_host_environment_id(raw: &str) -> bool {
    is_valid_machine_wire_id(raw) && !is_valid_pen_node_id(raw)
}

/// Returns `true` iff `raw` is a canonical 36-char hyphenated hex UUID (`8-4-4-4-12`).
pub fn is_canonical_uuid(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Validated Pen transport node ID (26-char lowercase base32 from pairing QR / Pen Noise identity).
///
/// Valid ONLY for Pen dialing (`openSocket`, `PenHttpMedia`, `replacesDeviceId`, Pen mesh
/// `/api/account/devices/revoke`, QR sign-key/mesh-join). NEVER valid as `MachineRef.nodeId` or
/// `ExpectedPoolOwner.nodeId`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PenNodeId(String);

impl PenNodeId {
    /// Parse and validate a 26-char lowercase base32 Pen transport node ID.
    pub fn parse(raw: &str) -> Result<Self, RoutingError> {
        if is_valid_pen_node_id(raw) {
            Ok(Self(raw.to_owned()))
        } else {
            Err(RoutingError::InvalidPenNodeId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Validated host environment ID (`HostStatus.thisMachine.nodeId`, `PhoneHello.environmentId`,
/// `MachineRef.nodeId`, `PoolOwner.nodeId`, `?machine=<nodeId>`).
///
/// Rejects 26-char lowercase base32 `PenNodeId` values with [`RoutingError::ConflatedPenNodeId`]
/// so mobile clients can never substitute a Pen QR transport ID into host-level wire fields.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostEnvironmentId(String);

impl HostEnvironmentId {
    /// Parse and validate a host environment ID, refusing Pen transport node IDs.
    pub fn parse(raw: &str) -> Result<Self, RoutingError> {
        if is_valid_pen_node_id(raw) {
            return Err(RoutingError::ConflatedPenNodeId);
        }
        if is_valid_machine_wire_id(raw) {
            Ok(Self(raw.to_owned()))
        } else {
            Err(RoutingError::InvalidHostEnvironmentId)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Clean a machine display name matching `crates/goat2-contracts/src/machine.rs::clean`.
pub(crate) fn clean_machine_name(raw: &str) -> Option<String> {
    let trimmed = js_trim(raw);
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > MAX_MACHINE_NAME_UTF16
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Decoded components of a composite UI remote thread ID
/// (`goat2-remote:<encodeURIComponent(nodeId)>:<rawThreadId>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedRemoteThreadId {
    pub machine_node_id: String,
    pub raw_thread_id: String,
}

/// Decode `goat2-remote:<encodeURIComponent(nodeId)>:<rawThreadId>` into
/// `{ machine_node_id, raw_thread_id }`, or `None` for local thread IDs or malformed strings.
///
/// Rejects wrong prefixes such as `"remote:"` (`P1-16`) and invalid percent-escapes.
pub fn parse_remote_thread_id(thread_id: &str) -> Option<ParsedRemoteThreadId> {
    let decoded = decode_remote_machine_thread_id(thread_id)?;
    Some(ParsedRemoteThreadId {
        machine_node_id: decoded.node_id,
        raw_thread_id: decoded.thread_id,
    })
}

/// Encode `(machine_node_id, raw_thread_id)` into the canonical composite UI remote thread ID.
pub fn encode_remote_thread_id(
    machine_node_id: &str,
    raw_thread_id: &str,
) -> Result<String, RoutingError> {
    let env_id = HostEnvironmentId::parse(machine_node_id)?;
    if raw_thread_id.is_empty() || raw_thread_id.chars().any(char::is_control) {
        return Err(RoutingError::InvalidHostEnvironmentId);
    }
    Ok(encode_remote_machine_thread_id(
        env_id.as_str(),
        raw_thread_id,
    ))
}

/// A paired host's distinct identity pair held by the mobile client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedHostRecord {
    /// Host `environmentId` / `thisMachine.nodeId` (UUID or host ID — NEVER the Pen QR ID).
    pub environment_id: String,
    /// 26-char lowercase base32 Pen transport node ID from QR pairing (optional if unknown).
    #[serde(default)]
    pub pen_node_id: Option<String>,
    /// Human-readable display name (`PhoneHello.label` / `thisMachine.name`).
    #[serde(default)]
    pub display_name: Option<String>,
}

/// Canonical wire `MachineRef` (`{ "nodeId": ..., "name": ... }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMachineRef {
    pub node_id: String,
    pub name: String,
}

/// Resolve the wire `MachineRef` for `target_env_id`.
///
/// Fixes `P0-01`: ALWAYS emits the host's `environment_id` (NEVER the Pen transport `pen_node_id`),
/// and fails closed with [`RoutingError::ConflatedPenNodeId`] if a Pen transport ID is passed.
pub fn resolve_wire_machine_ref(
    target_env_id: &str,
    paired_hosts: &[PairedHostRecord],
) -> Result<WireMachineRef, RoutingError> {
    let trimmed = js_trim(target_env_id);
    let env_id = HostEnvironmentId::parse(trimmed)?;

    if let Some(paired) = paired_hosts
        .iter()
        .find(|host| js_trim(&host.environment_id) == env_id.as_str())
    {
        // Re-validate the stored paired environment_id so a corrupted record cannot slip a Pen ID onto the wire.
        let paired_env = HostEnvironmentId::parse(js_trim(&paired.environment_id))?;
        let name = paired
            .display_name
            .as_deref()
            .and_then(clean_machine_name)
            .unwrap_or_else(|| paired_env.as_str().to_owned());
        return Ok(WireMachineRef {
            node_id: paired_env.into_string(),
            name,
        });
    }

    let name = clean_machine_name(env_id.as_str()).ok_or(RoutingError::InvalidMachineName)?;
    Ok(WireMachineRef {
        node_id: env_id.into_string(),
        name,
    })
}

/// Split a UI thread ID (either local or `goat2-remote:<env>:<raw>`) into its wire `raw_thread_id`
/// and optional `WireMachineRef` for remote threads (`P0-19`, `P0-24`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedWireThreadTarget {
    pub raw_thread_id: String,
    pub target_env_id: String,
    pub machine: Option<WireMachineRef>,
}

/// Resolve any UI thread ID (local or `goat2-remote:...`) against the connected host environment ID
/// and paired host list.
pub fn resolve_wire_thread_target(
    ui_thread_id: &str,
    connected_env_id: &str,
    paired_hosts: &[PairedHostRecord],
) -> Result<ResolvedWireThreadTarget, RoutingError> {
    let connected = HostEnvironmentId::parse(js_trim(connected_env_id))?;
    if let Some(remote) = parse_remote_thread_id(ui_thread_id) {
        let machine_ref = resolve_wire_machine_ref(&remote.machine_node_id, paired_hosts)?;
        let is_local_to_connected = machine_ref.node_id == connected.as_str();
        return Ok(ResolvedWireThreadTarget {
            raw_thread_id: remote.raw_thread_id,
            target_env_id: machine_ref.node_id.clone(),
            machine: if is_local_to_connected {
                None
            } else {
                Some(machine_ref)
            },
        });
    }
    Ok(ResolvedWireThreadTarget {
        raw_thread_id: ui_thread_id.to_owned(),
        target_env_id: connected.into_string(),
        machine: None,
    })
}
