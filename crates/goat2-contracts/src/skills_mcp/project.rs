//! Project-level MCP server override entries (`{ "disabled": true }` tombstones) and unresolved
//! `${...}` secret placeholder guards.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::McpServerConfig;

/// Returns `true` when `value` contains an unresolved `${...}` secret placeholder (raw or
/// URL-percent-encoded `$%7B...%7D` / `%24%7B...%7D`), such as `${API_KEY}` or `${env:TOKEN}`.
///
/// Uses a linear scan without backtracking so untrusted inputs cannot cause catastrophic regex
/// work. Empty `${}` and bare `{...}` without `$` are not treated as placeholders.
pub fn contains_unresolved_secret_placeholder(value: &str) -> bool {
    let bytes = value.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        // Match raw `${`, or percent-encoded `$%7B` / `%24%7B` (case-insensitive hex).
        let open_end = if i + 1 < len && bytes[i] == b'$' && bytes[i + 1] == b'{' {
            Some((i + 2, false))
        } else if i + 3 < len
            && bytes[i] == b'$'
            && bytes[i + 1] == b'%'
            && bytes[i + 2] == b'7'
            && bytes[i + 3].eq_ignore_ascii_case(&b'b')
        {
            Some((i + 4, true))
        } else if i + 5 < len
            && bytes[i] == b'%'
            && bytes[i + 1] == b'2'
            && bytes[i + 2] == b'4'
            && bytes[i + 3] == b'%'
            && bytes[i + 4] == b'7'
            && bytes[i + 5].eq_ignore_ascii_case(&b'b')
        {
            Some((i + 6, true))
        } else {
            None
        };

        if let Some((start, encoded)) = open_end {
            let mut j = start;
            let mut saw_ident = false;
            while j < len {
                let b = bytes[j];
                if !encoded && b == b'}' {
                    if saw_ident {
                        return true;
                    }
                    break;
                }
                if encoded
                    && j + 2 < len
                    && b == b'%'
                    && bytes[j + 1] == b'7'
                    && bytes[j + 2].eq_ignore_ascii_case(&b'd')
                {
                    if saw_ident {
                        return true;
                    }
                    break;
                }
                if b == b'{' || b == b'\r' || b == b'\n' {
                    break;
                }
                if !b.is_ascii_whitespace() {
                    saw_ident = true;
                }
                j += 1;
            }
        }
        i += 1;
    }
    false
}

impl McpServerConfig {
    /// Returns whether this configured MCP server is currently enabled.
    pub fn is_enabled(&self) -> bool {
        match self {
            Self::Stdio { enabled, .. } | Self::Http { enabled, .. } => *enabled,
        }
    }
}

/// One entry in a project-level MCP server override map.
///
/// Accepts either a full [`McpServerConfig`] or a bare `{ "disabled": true }` tombstone that
/// suppresses an inherited global/parent MCP server of the same name without re-specifying its
/// transport, command, or URL.
#[derive(Clone, PartialEq, Eq)]
pub enum ProjectMcpServerEntry {
    /// Bare `{ "disabled": true }` tombstone suppressing an inherited server.
    Disabled,
    /// Full stdio or HTTP server definition (which may itself set `enabled: false`/`disabled: true`).
    Server(McpServerConfig),
}

impl std::fmt::Debug for ProjectMcpServerEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disabled => f.write_str("ProjectMcpServerEntry::Disabled"),
            Self::Server(_) => f.write_str("ProjectMcpServerEntry::Server(<redacted>)"),
        }
    }
}

impl Serialize for ProjectMcpServerEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Disabled => serde_json::json!({ "disabled": true }).serialize(serializer),
            Self::Server(cfg) => cfg.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ProjectMcpServerEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let Some(obj) = value.as_object() else {
            return Err(serde::de::Error::custom(
                "invalid project MCP server entry: expected JSON object",
            ));
        };
        if !obj.contains_key("transport") {
            if obj.len() == 1 && obj.get("disabled") == Some(&Value::Bool(true)) {
                return Ok(Self::Disabled);
            }
            return Err(serde::de::Error::custom(
                "invalid project MCP server entry: expected { \"disabled\": true } tombstone or full stdio/http server config",
            ));
        }
        let cfg = serde_json::from_value::<McpServerConfig>(value).map_err(|_| {
            serde::de::Error::custom(
                "invalid project MCP server entry: malformed stdio or http server configuration",
            )
        })?;
        Ok(Self::Server(cfg))
    }
}

/// Merges project-level MCP server overrides on top of inherited global/parent servers.
///
/// - A bare `{ "disabled": true }` tombstone removes the inherited server of the same name so it
///   is never resolved, mounted, or dialed.
/// - A full server entry with `enabled: false` (or `disabled: true`) overrides the inherited
///   server as disabled (also suppressing it at resolution time).
/// - A full enabled server entry adds or replaces the server.
pub fn merge_project_mcp_servers(
    inherited: &BTreeMap<String, McpServerConfig>,
    project_overrides: &BTreeMap<String, ProjectMcpServerEntry>,
) -> BTreeMap<String, McpServerConfig> {
    let mut effective = inherited.clone();
    for (name, entry) in project_overrides {
        match entry {
            ProjectMcpServerEntry::Disabled => {
                effective.remove(name);
            }
            ProjectMcpServerEntry::Server(cfg) => {
                if cfg.is_enabled() {
                    effective.insert(name.clone(), cfg.clone());
                } else {
                    effective.remove(name);
                }
            }
        }
    }
    effective
}

/// Parses a project MCP override JSON document — either a direct `{ "<name>": <entry> }` map or
/// a `{ "mcpServers": { "<name>": <entry> } }` wrapper.
pub fn parse_project_mcp_overrides(
    raw: &Value,
) -> Result<BTreeMap<String, ProjectMcpServerEntry>, String> {
    let obj = raw
        .as_object()
        .ok_or_else(|| "project MCP overrides must be a JSON object".to_owned())?;
    let map_val = obj.get("mcpServers").unwrap_or(raw);
    serde_json::from_value::<BTreeMap<String, ProjectMcpServerEntry>>(map_val.clone()).map_err(
        |_| {
            "invalid project MCP overrides: expected map of server configs or { \"disabled\": true } tombstones"
                .to_owned()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills_mcp::McpSecretSlot;
    use serde_json::json;

    #[test]
    fn detects_raw_and_percent_encoded_unresolved_secret_placeholders() {
        for bad in [
            "https://api.example.com/${TOKEN}/mcp",
            "https://api.example.com/mcp?key=${API_KEY}",
            "Bearer ${env:MCP_SECRET}",
            "Bearer ${SECRET:-fallback}",
            "https://api.example.com/$%7BTOKEN%7D/mcp",
            "https://api.example.com/%24%7btoken%7d/mcp",
            "prefix-${A}-suffix",
        ] {
            assert!(
                contains_unresolved_secret_placeholder(bad),
                "expected placeholder detection for: {bad}"
            );
        }
        for ok in [
            "https://api.example.com/mcp",
            "Bearer ghp_1234567890abcdef",
            "https://api.example.com/{id}/mcp",
            "price-$100",
            "empty-${}",
            "unclosed-${TOKEN",
            "spaces-${   }",
        ] {
            assert!(
                !contains_unresolved_secret_placeholder(ok),
                "unexpected false positive for: {ok}"
            );
        }
    }

    #[test]
    fn project_disabled_tombstone_suppresses_inherited_mcp_servers() {
        let inherited = BTreeMap::from([
            (
                "linear".to_owned(),
                McpServerConfig::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/mcp".into(),
                    headers: BTreeMap::from([("Authorization".into(), McpSecretSlot::default())]),
                },
            ),
            (
                "github".to_owned(),
                McpServerConfig::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "server-github".into()],
                    env: BTreeMap::new(),
                },
            ),
            (
                "docs".to_owned(),
                McpServerConfig::Http {
                    enabled: true,
                    url: "https://docs.example.com/mcp".into(),
                    headers: BTreeMap::new(),
                },
            ),
        ]);

        let overrides = parse_project_mcp_overrides(&json!({
            "mcpServers": {
                "linear": { "disabled": true },
                "github": { "transport": "stdio", "command": "npx", "disabled": true },
                "local": { "transport": "http", "url": "http://127.0.0.1:4100/mcp" }
            }
        }))
        .expect("parse project overrides");

        assert_eq!(
            overrides.get("linear"),
            Some(&ProjectMcpServerEntry::Disabled)
        );
        let merged = merge_project_mcp_servers(&inherited, &overrides);
        assert!(
            !merged.contains_key("linear"),
            "bare {{ disabled: true }} tombstone must suppress inherited HTTP server"
        );
        assert!(
            !merged.contains_key("github"),
            "full disabled override must suppress inherited stdio server"
        );
        assert!(
            merged.contains_key("docs"),
            "unmentioned inherited server must remain active"
        );
        assert!(
            merged.contains_key("local"),
            "project-added enabled server must be included"
        );

        // Invalid tombstones must fail closed.
        for invalid in [
            json!({ "disabled": false }),
            json!({ "disabled": true, "extra": 1 }),
            json!({ "disabled": "true" }),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<ProjectMcpServerEntry>(invalid.clone()).is_err(),
                "invalid tombstone accepted: {invalid}"
            );
        }
    }
}
