//! MCP server names and registrations for the OpenCode 2 session.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/permissions.ts:19-24` (`goatMcpServerName`,
//! `cuaMcpServerName`) and `apps/engine-helper/src/engines/opencode/goatMcpConfig.ts:5-69`
//! (`goatRemoteMcpConfig`, `isReservedOpenCodeMcpName`, `externalOpenCodeMcpConfig`), which both
//! OpenCode generations share. The OpenCode 1 slice ports the same config helpers privately in
//! `v1/goat_mcp.rs`; the two can merge into `common` once both land.

use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The first 16 hex digits of the thread id's SHA-256.
fn digest(thread_id: &str) -> String {
    Sha256::digest(thread_id.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `permissions.ts:20-23` `goatMcpServerName`.
pub(super) fn goat_mcp_server_name(thread_id: &str) -> String {
    let sanitized: String = thread_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized == thread_id && sanitized.encode_utf16().count() <= 56 {
        format!("goat-{sanitized}")
    } else {
        format!("goat-{}", digest(thread_id))
    }
}

/// `permissions.ts:24` `cuaMcpServerName`.
pub(super) fn cua_mcp_server_name(thread_id: &str) -> String {
    format!("cua-driver-{}", digest(thread_id))
}

/// `goatMcpConfig.ts:5-10` `goatRemoteMcpConfig`.
pub(super) fn goat_remote_config(endpoint: &str, authorization: &str) -> Value {
    json!({"type": "remote", "url": endpoint, "headers": {"Authorization": authorization}, "oauth": false})
}

/// `goatMcpConfig.ts:22-48` `isReservedOpenCodeMcpName`: empty, padded, wildcard or path
/// characters, or a `goat` / `cua-driver` / `cua_driver` name or prefix (any case).
pub(super) fn reserved_name(name: &str) -> bool {
    let unsafe_char = |c: char| {
        (c as u32) < 0x20 || c == '\u{7f}' || c.is_whitespace() || "*?[]{}/\\".contains(c)
    };
    if name.trim().is_empty()
        || name.trim() != name
        || name.contains("..")
        || name.chars().any(unsafe_char)
    {
        return true;
    }
    let lower = name.to_lowercase();
    ["goat", "cua-driver", "cua_driver"].iter().any(|prefix| {
        lower
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-') || rest.starts_with('_'))
    })
}

/// `goatMcpConfig.ts:54-69` `externalOpenCodeMcpConfig`.
pub(super) fn external_config(server: &ResolvedExternalMcpServer) -> Value {
    match &server.transport {
        ExternalMcpTransport::Http { url, headers } => {
            json!({"type": "remote", "url": url, "headers": headers, "oauth": false})
        }
        ExternalMcpTransport::Stdio { command, args, env } => {
            let mut line = vec![command.clone()];
            line.extend(args.iter().cloned());
            json!({"type": "local", "command": line, "environment": env})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goat_names_keep_safe_short_ids_and_hash_the_rest() {
        assert_eq!(goat_mcp_server_name("thread-v2"), "goat-thread-v2");
        let hashed = goat_mcp_server_name("thread with spaces");
        assert!(
            hashed.starts_with("goat-") && hashed.len() == 21,
            "{hashed}"
        );
        assert_eq!(goat_mcp_server_name(&"a".repeat(57)).len(), 21);
        assert_eq!(
            goat_mcp_server_name(&"a".repeat(56)),
            format!("goat-{}", "a".repeat(56))
        );
        // sha256("thread-v2") starts with these 16 hex digits.
        assert_eq!(cua_mcp_server_name("abc"), "cua-driver-ba7816bf8f01cfea");
    }

    #[test]
    fn reserved_names_cover_goat_cua_and_unsafe_characters() {
        for reserved in [
            "",
            " ",
            " pad",
            "goat",
            "GOAT_x",
            "goat-1",
            "cua-driver",
            "cua_driver_x",
            "a..b",
            "a*b",
            "a/b",
            "a b",
            "a\u{7f}",
        ] {
            assert!(reserved_name(reserved), "{reserved:?}");
        }
        for allowed in ["goatee", "github", "cua-drivers", "my_server-1"] {
            assert!(!reserved_name(allowed), "{allowed:?}");
        }
    }
}
