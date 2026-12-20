//! Canonical host-scoped thread identifiers, remote-machine thread identifiers,
//! fleet remote machine keys, and `MachineRef` normalization.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Standard delimiter separating environment ID and thread ID (`<env>::<tid>`).
pub const HOST_SCOPED_DELIMITER: &str = "::";

/// Prefix for fleet-relayed remote-machine thread IDs (`goat2-remote:<enc(nodeId)>:<tid>`).
pub const REMOTE_THREAD_PREFIX: &str = "goat2-remote:";

/// Prefix for phone fleet remote machine keys (`goat2-fleet-remote:<enc(env)>:<enc(nodeId)>`).
pub const FLEET_REMOTE_MACHINE_PREFIX: &str = "goat2-fleet-remote:";

/// Maximum UTF-8 length for a `MachineRef` node ID or display name.
pub const MAX_MACHINE_REF_LEN: usize = 256;

/// Canonical wire-identical machine reference (`crates/goat2-contracts/src/machine.rs:MachineRef`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineRef {
    pub node_id: String,
    pub name: String,
}

impl<'de> Deserialize<'de> for MachineRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RawMachineRef {
            node_id: String,
            name: String,
        }
        let raw = RawMachineRef::deserialize(deserializer)?;
        normalize_machine_ref(&raw.node_id, &raw.name).map_err(serde::de::Error::custom)
    }
}

/// Errors returned when formatting or normalizing wire identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IdError {
    #[error("invalid machine node id: {reason}")]
    InvalidNodeId { reason: &'static str },
    #[error("invalid machine display name: {reason}")]
    InvalidMachineName { reason: &'static str },
    #[error("invalid thread id: {reason}")]
    InvalidThreadId { reason: &'static str },
    #[error("invalid environment id: {reason}")]
    InvalidEnvironmentId { reason: &'static str },
}

/// Host-scoped thread identity preventing collisions across paired machines.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostScopedThreadId {
    pub environment_id: String,
    pub thread_id: String,
}

impl HostScopedThreadId {
    pub fn new(environment_id: impl Into<String>, thread_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            thread_id: thread_id.into(),
        }
    }

    pub fn composite_id(&self) -> String {
        format_host_scoped_thread_id(Some(&self.environment_id), &self.thread_id)
    }

    pub fn format(environment_id: Option<&str>, thread_id: &str) -> String {
        format_host_scoped_thread_id(environment_id, thread_id)
    }

    pub fn parse(raw: &str, default_environment_id: &str) -> Self {
        parse_host_scoped_thread_id(raw, default_environment_id)
    }

    pub fn parse_strict(raw: &str) -> Option<Self> {
        parse_host_scoped_thread_id_strict(raw)
    }
}

/// Parsed fleet-relayed remote-machine thread identifier (`goat2-remote:<enc(nodeId)>:<tid>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMachineThreadId {
    pub node_id: String,
    pub thread_id: String,
}

impl RemoteMachineThreadId {
    pub fn format(node_id: &str, thread_id: &str) -> Result<String, IdError> {
        format_remote_machine_thread_id(node_id, thread_id)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        parse_remote_machine_thread_id(raw)
    }

    pub fn parse_from_scoped(raw: &str) -> Option<Self> {
        let scoped = parse_host_scoped_thread_id(raw, "");
        parse_remote_machine_thread_id(&scoped.thread_id)
    }
}

/// Phone fleet remote machine key (`goat2-fleet-remote:<enc(env)>:<enc(nodeId)>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetRemoteMachineKey {
    pub environment_id: String,
    pub node_id: String,
}

impl FleetRemoteMachineKey {
    pub fn format(environment_id: &str, node_id: &str) -> Result<String, IdError> {
        format_fleet_remote_machine_key(environment_id, node_id)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        parse_fleet_remote_machine_key(raw)
    }
}

/// Formats `<environment_id>::<thread_id>`, using lossless length-prefixed escaping
/// (`::$<len>:<env><tid>`) when `environment_id` contains `::` or ends with `:`.
pub fn format_host_scoped_thread_id(environment_id: Option<&str>, thread_id: &str) -> String {
    let env = environment_id.unwrap_or("").trim();
    let tid = thread_id.trim();
    if env.is_empty() {
        return tid.to_owned();
    }
    if env.contains(HOST_SCOPED_DELIMITER) || env.ends_with(':') {
        format!("::${}:{}{}", env.len(), env, tid)
    } else {
        format!("{env}{HOST_SCOPED_DELIMITER}{tid}")
    }
}

/// Parses a host-scoped or unscoped thread identifier, resolving unscoped IDs against
/// `default_environment_id`.
pub fn parse_host_scoped_thread_id(raw: &str, default_environment_id: &str) -> HostScopedThreadId {
    if let Some(parsed) = parse_host_scoped_thread_id_strict(raw) {
        return parsed;
    }
    HostScopedThreadId {
        environment_id: default_environment_id.trim().to_owned(),
        thread_id: raw.trim().to_owned(),
    }
}

/// Strictly parses a host-scoped thread identifier (`::$<len>:<env><tid>` or `<env>::<tid>`).
/// Returns `None` when unscoped or when either component is empty.
pub fn parse_host_scoped_thread_id_strict(raw: &str) -> Option<HostScopedThreadId> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("::$")
        && let Some(colon_idx) = rest.find(':')
        && colon_idx > 0
        && let Ok(env_len) = rest[..colon_idx].parse::<usize>()
    {
        let payload = &rest[colon_idx + 1..];
        if env_len > 0 && env_len < payload.len() && payload.is_char_boundary(env_len) {
            let env = &payload[..env_len];
            let tid = &payload[env_len..];
            if !env.trim().is_empty() && !tid.trim().is_empty() {
                return Some(HostScopedThreadId {
                    environment_id: env.to_owned(),
                    thread_id: tid.to_owned(),
                });
            }
        }
    }

    let idx = trimmed.find(HOST_SCOPED_DELIMITER)?;
    if idx == 0 || idx + HOST_SCOPED_DELIMITER.len() >= trimmed.len() {
        return None;
    }
    let env = trimmed[..idx].trim();
    let tid = trimmed[idx + HOST_SCOPED_DELIMITER.len()..].trim();
    if env.is_empty() || tid.is_empty() {
        return None;
    }
    Some(HostScopedThreadId {
        environment_id: env.to_owned(),
        thread_id: tid.to_owned(),
    })
}

/// Formats `goat2-remote:<enc(nodeId)>:<tid>` using JS `encodeURIComponent` rules for `node_id`.
pub fn format_remote_machine_thread_id(node_id: &str, thread_id: &str) -> Result<String, IdError> {
    let node = node_id.trim();
    if node.is_empty() || has_control_chars(node) {
        return Err(IdError::InvalidNodeId {
            reason: "node_id must be non-empty and free of control characters",
        });
    }
    let tid = thread_id.trim();
    if tid.is_empty() || has_control_chars(tid) {
        return Err(IdError::InvalidThreadId {
            reason: "thread_id must be non-empty and free of control characters",
        });
    }
    Ok(format!(
        "{REMOTE_THREAD_PREFIX}{}:{tid}",
        encode_uri_component(node)
    ))
}

/// Parses `goat2-remote:<enc(nodeId)>:<tid>`, rejecting malformed percent escapes or empty parts.
pub fn parse_remote_machine_thread_id(raw: &str) -> Option<RemoteMachineThreadId> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix(REMOTE_THREAD_PREFIX)?;
    let colon = rest.find(':')?;
    let encoded_node = &rest[..colon];
    let tid = &rest[colon + 1..];
    if encoded_node.is_empty() || tid.is_empty() {
        return None;
    }
    let node_id = decode_uri_component(encoded_node)?;
    if node_id.trim().is_empty() || has_control_chars(&node_id) || has_control_chars(tid) {
        return None;
    }
    Some(RemoteMachineThreadId {
        node_id,
        thread_id: tid.to_owned(),
    })
}

/// Formats `goat2-fleet-remote:<enc(environmentId)>:<enc(nodeId)>` matching RN `fleetMachineKey.ts`.
pub fn format_fleet_remote_machine_key(
    environment_id: &str,
    node_id: &str,
) -> Result<String, IdError> {
    let env = environment_id.trim();
    if env.is_empty() || has_control_chars(env) {
        return Err(IdError::InvalidEnvironmentId {
            reason: "environment_id must be non-empty and free of control characters",
        });
    }
    let node = node_id.trim();
    if node.is_empty() || has_control_chars(node) {
        return Err(IdError::InvalidNodeId {
            reason: "node_id must be non-empty and free of control characters",
        });
    }
    Ok(format!(
        "{FLEET_REMOTE_MACHINE_PREFIX}{}:{}",
        encode_uri_component(env),
        encode_uri_component(node)
    ))
}

/// Parses `goat2-fleet-remote:<enc(environmentId)>:<enc(nodeId)>`.
pub fn parse_fleet_remote_machine_key(raw: &str) -> Option<FleetRemoteMachineKey> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix(FLEET_REMOTE_MACHINE_PREFIX)?;
    let colon = rest.find(':')?;
    let encoded_env = &rest[..colon];
    let encoded_node = &rest[colon + 1..];
    if encoded_env.is_empty() || encoded_node.is_empty() {
        return None;
    }
    let environment_id = decode_uri_component(encoded_env)?;
    let node_id = decode_uri_component(encoded_node)?;
    if environment_id.trim().is_empty()
        || node_id.trim().is_empty()
        || has_control_chars(&environment_id)
        || has_control_chars(&node_id)
    {
        return None;
    }
    Some(FleetRemoteMachineKey {
        environment_id,
        node_id,
    })
}

/// Extracts the underlying transport environment ID from a fleet remote machine key, or returns
/// `key` unchanged when it is already a direct environment ID.
pub fn machine_transport_id(key: &str) -> String {
    match parse_fleet_remote_machine_key(key) {
        Some(parsed) => parsed.environment_id,
        None => key.to_owned(),
    }
}

/// Validates and normalizes a `(node_id, name)` pair against `goat2-contracts::MachineRef` rules.
pub fn normalize_machine_ref(node_id: &str, name: &str) -> Result<MachineRef, IdError> {
    let node = node_id.trim();
    if node.is_empty() || node.len() > MAX_MACHINE_REF_LEN {
        return Err(IdError::InvalidNodeId {
            reason: "node_id must be 1..=256 bytes",
        });
    }
    let mut node_bytes = node.bytes();
    let Some(first) = node_bytes.next() else {
        return Err(IdError::InvalidNodeId {
            reason: "node_id must be non-empty",
        });
    };
    if !first.is_ascii_alphanumeric() {
        return Err(IdError::InvalidNodeId {
            reason: "node_id must start with an ASCII letter or digit",
        });
    }
    if !node_bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        return Err(IdError::InvalidNodeId {
            reason: "node_id may contain only ASCII letters, digits, `.`, `_`, or `-`",
        });
    }

    let trimmed_name = name.trim();
    if trimmed_name.is_empty() || trimmed_name.encode_utf16().count() > MAX_MACHINE_REF_LEN {
        return Err(IdError::InvalidMachineName {
            reason: "name must be 1..=256 UTF-16 code units and not whitespace-only",
        });
    }
    if has_control_chars(trimmed_name) {
        return Err(IdError::InvalidMachineName {
            reason: "name must not contain control or line-separator characters",
        });
    }

    Ok(MachineRef {
        node_id: node.to_owned(),
        name: trimmed_name.to_owned(),
    })
}

fn has_control_chars(value: &str) -> bool {
    value.chars().any(|c| {
        let code = c as u32;
        code <= 0x1F || (0x7F..=0x9F).contains(&code) || matches!(c, '\u{2028}' | '\u{2029}')
    })
}

/// Matches ECMAScript `encodeURIComponent` (unreserved: `A-Z a-z 0-9 - _ . ! ~ * ' ( )`).
fn encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

/// Strict UTF-8 percent-decoder matching ECMAScript `decodeURIComponent`.
fn decode_uri_component(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_scoped_round_trips_standard_and_escaped_env_ids() {
        let std_fmt = HostScopedThreadId::format(Some("mbp-hub"), "thr_1");
        assert_eq!(std_fmt, "mbp-hub::thr_1");
        assert_eq!(
            HostScopedThreadId::parse(&std_fmt, "fallback"),
            HostScopedThreadId::new("mbp-hub", "thr_1")
        );

        // Environment ID containing `::` or trailing `:` must round-trip losslessly.
        let special = HostScopedThreadId::format(Some("env::alpha:"), "thr_2::sub");
        assert!(special.starts_with("::$"));
        let parsed = HostScopedThreadId::parse(&special, "fallback");
        assert_eq!(parsed, HostScopedThreadId::new("env::alpha:", "thr_2::sub"));

        // Unscoped ID falls back to default environment ID.
        assert_eq!(
            HostScopedThreadId::parse("thr_plain", "env-default"),
            HostScopedThreadId::new("env-default", "thr_plain")
        );
        assert_eq!(HostScopedThreadId::parse_strict("thr_plain"), None);

        // Blank environment leaves thread ID unscoped.
        assert_eq!(HostScopedThreadId::format(Some("   "), " thr_3 "), "thr_3");
    }

    #[test]
    fn remote_machine_thread_id_encodes_and_decodes_percent_escapes() {
        let encoded = RemoteMachineThreadId::format("node:alpha/1", "thr_9").unwrap();
        assert_eq!(encoded, "goat2-remote:node%3Aalpha%2F1:thr_9");
        let decoded = RemoteMachineThreadId::parse(&encoded).unwrap();
        assert_eq!(
            decoded,
            RemoteMachineThreadId {
                node_id: "node:alpha/1".to_owned(),
                thread_id: "thr_9".to_owned(),
            }
        );

        // Unwraps outer env:: wrapper as well.
        let scoped = HostScopedThreadId::format(Some("hub-1"), &encoded);
        assert_eq!(
            RemoteMachineThreadId::parse_from_scoped(&scoped),
            Some(decoded)
        );

        // Rejects empty node/thread or invalid percent escape.
        assert_eq!(RemoteMachineThreadId::parse("goat2-remote::thr_1"), None);
        assert_eq!(RemoteMachineThreadId::parse("goat2-remote:node:"), None);
        assert_eq!(RemoteMachineThreadId::parse("goat2-remote:%ZZ:thr_1"), None);
        assert_eq!(RemoteMachineThreadId::parse("thr_local"), None);
    }

    #[test]
    fn fleet_remote_machine_key_matches_rn_contract() {
        let key = FleetRemoteMachineKey::format("env:1", "node/2").unwrap();
        assert_eq!(key, "goat2-fleet-remote:env%3A1:node%2F2");
        assert_eq!(
            FleetRemoteMachineKey::parse(&key),
            Some(FleetRemoteMachineKey {
                environment_id: "env:1".to_owned(),
                node_id: "node/2".to_owned(),
            })
        );
        assert_eq!(machine_transport_id(&key), "env:1");
        assert_eq!(machine_transport_id("env-direct"), "env-direct");
    }

    #[test]
    fn normalize_machine_ref_enforces_contract_rules() {
        let normalized = normalize_machine_ref("  mac-studio.01 ", "  Mac Studio  ").unwrap();
        assert_eq!(normalized.node_id, "mac-studio.01");
        assert_eq!(normalized.name, "Mac Studio");
        let json = serde_json::to_string(&normalized).unwrap();
        assert_eq!(json, r#"{"nodeId":"mac-studio.01","name":"Mac Studio"}"#);
        let round_trip: MachineRef = serde_json::from_str(&json).unwrap();
        assert_eq!(round_trip, normalized);

        // Reject invalid leading punctuation, control chars, whitespace-only name, over-length.
        assert!(matches!(
            normalize_machine_ref("-bad-start", "Host"),
            Err(IdError::InvalidNodeId { .. })
        ));
        assert!(matches!(
            normalize_machine_ref("bad/slash", "Host"),
            Err(IdError::InvalidNodeId { .. })
        ));
        assert!(matches!(
            normalize_machine_ref("ok-node", "   "),
            Err(IdError::InvalidMachineName { .. })
        ));
        assert!(matches!(
            normalize_machine_ref("ok-node", "bad\nname"),
            Err(IdError::InvalidMachineName { .. })
        ));
        assert!(matches!(
            normalize_machine_ref(&"a".repeat(257), "Host"),
            Err(IdError::InvalidNodeId { .. })
        ));
        // Valid 120-char Korean machine name (>256 UTF-8 bytes, <=256 UTF-16 units) succeeds.
        let korean_name = "맥".repeat(120);
        assert!(normalize_machine_ref("mac-kr", &korean_name).is_ok());
        // Invalid MachineRef JSON is rejected during deserialization.
        assert!(serde_json::from_str::<MachineRef>(r#"{"nodeId":"-bad","name":"Host"}"#).is_err());
    }
}
