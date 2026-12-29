//! Canonical thread reference parsing and formatting across mobile & host encodings:
//! - bare `<raw_id>`
//! - host-scoped `<env>::<raw_id>`
//! - Android length-prefixed `::$<len>:<env><raw_id>` (for host IDs containing `::` or ending in `:`)
//! - remote-encoded `goat2-remote:<encodeURIComponent(nodeId)>:<raw_id>` (via `indexes::decode_remote_machine_thread_id`)

use crate::indexes::{decode_remote_machine_thread_id, js_trim};
use crate::ingest::normalize_thread_lookup_key;

/// Normalized `(environment_id, raw_thread_id)` pair parsed from any client/host thread ID encoding.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ParsedThreadRef {
    pub environment_id: String,
    pub raw_thread_id: String,
}

/// Parses an Android length-prefixed host-scoped ID (`::$<len>:<env><thread>`), returning
/// `Some((env, raw_thread_id))` when well-formed.
fn parse_length_prefixed(trimmed: &str) -> Option<(&str, &str)> {
    let rest = trimmed.strip_prefix("::$")?;
    let sep = rest.find(':')?;
    if sep == 0 {
        return None;
    }
    let env_len: usize = rest[..sep].parse().ok()?;
    let payload = &rest[sep + 1..];
    // `env_len` is measured in UTF-16 code units on Kotlin (`String.length`), matching ASCII byte
    // length for standard host IDs; walk char boundaries safely so non-ASCII never panics.
    if env_len == 0 {
        return None;
    }
    let mut utf16_seen = 0usize;
    let mut split_byte = None;
    for (byte_idx, ch) in payload.char_indices() {
        if utf16_seen == env_len {
            split_byte = Some(byte_idx);
            break;
        }
        utf16_seen = utf16_seen.saturating_add(ch.len_utf16());
        if utf16_seen > env_len {
            return None;
        }
    }
    let split = split_byte?;
    if split == 0 || split >= payload.len() {
        return None;
    }
    let env = &payload[..split];
    let tid = &payload[split..];
    (!env.is_empty() && !tid.is_empty()).then_some((env, tid))
}

/// Normalizes any raw, host-scoped, length-prefixed, or `goat2-remote:` thread reference into
/// `(environment_id, raw_thread_id)`.
pub fn parse_thread_ref(id: &str, default_env: &str) -> ParsedThreadRef {
    let trimmed = js_trim(id);
    let fallback_env = js_trim(default_env);
    if trimmed.is_empty() {
        return ParsedThreadRef {
            environment_id: fallback_env.to_owned(),
            raw_thread_id: String::new(),
        };
    }

    if let Some((env, tid)) = parse_length_prefixed(trimmed) {
        if let Some(remote) = decode_remote_machine_thread_id(tid) {
            let remote_env = js_trim(&remote.node_id);
            let remote_tid = js_trim(&remote.thread_id);
            return ParsedThreadRef {
                environment_id: if remote_env.is_empty() {
                    env.to_owned()
                } else {
                    remote_env.to_owned()
                },
                raw_thread_id: remote_tid.to_owned(),
            };
        }
        return ParsedThreadRef {
            environment_id: env.to_owned(),
            raw_thread_id: tid.to_owned(),
        };
    }

    let fallback_opt = (!fallback_env.is_empty()).then_some(fallback_env);
    if let Some(norm) = normalize_thread_lookup_key(fallback_opt, trimmed) {
        return ParsedThreadRef {
            environment_id: norm.node_id.unwrap_or_default(),
            raw_thread_id: norm.raw_thread_id,
        };
    }

    ParsedThreadRef {
        environment_id: fallback_env.to_owned(),
        raw_thread_id: trimmed.to_owned(),
    }
}

/// Extracts the bare host thread ID from any raw, host-scoped, length-prefixed, or remote-encoded ID.
pub fn raw_thread_id(id: &str) -> String {
    parse_thread_ref(id, "").raw_thread_id
}

/// Extracts an explicit environment/machine ID encoded inside `id`, if present.
pub fn explicit_environment_id(id: &str) -> Option<String> {
    let parsed = parse_thread_ref(id, "");
    (!parsed.environment_id.is_empty()).then_some(parsed.environment_id)
}

/// Formats a host-scoped thread ID matching `HostScopedThreadID` / `HostScopedThreadId`:
/// uses `::$<len>:<env><raw>` when `env` contains `::` or ends with `:`, otherwise `<env>::<raw>`.
pub fn format_host_scoped_id(environment_id: &str, thread_id: &str) -> String {
    let env = js_trim(environment_id);
    let raw = raw_thread_id(thread_id);
    if env.is_empty() {
        return raw;
    }
    if env.contains("::") || env.ends_with(':') {
        let utf16_len = env.encode_utf16().count();
        format!("::${utf16_len}:{env}{raw}")
    } else {
        format!("{env}::{raw}")
    }
}

/// Canonical deterministic scope key (`"{machine_id}:{raw_thread_id}"`) used for tie-breaking
/// and Priority holds/releases across platforms.
pub fn canonical_scope_key(machine_id: &str, thread_id: &str) -> String {
    let env = js_trim(machine_id);
    let raw = raw_thread_id(thread_id);
    format!("{env}:{raw}")
}

/// Internal lookup key joining `(machine_id, raw_thread_id)` with NUL.
pub(crate) fn machine_raw_key(machine_id: &str, raw_id: &str) -> String {
    format!("{machine_id}\0{raw_id}")
}
