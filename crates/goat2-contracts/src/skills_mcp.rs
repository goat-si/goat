//! W4-3 Slice 1 contracts: Global Skills inventory, external MCP servers (redacted persisted/wire
//! config + write-only secret input), and Agent Tools settings.
//!
//! Sources (GOAT v1 @ `916b5ccc1b2`):
//! - `packages/contracts/src/mcpServers.ts` (`McpServerName`, `EnvKey`, `HeaderName`,
//!   `McpServerUrl`, `GoatMcpServer`, `GOAT_MCP_SERVER_SUPPORT`)
//! - `packages/contracts/src/globalSkills.ts` (`GOAT_SKILL_SCOPE`, `GOAT_SKILL_NAME_PREFIX`)
//! - `packages/contracts/src/builtinSkills.ts` (`BuiltInSkillName`)
//! - `packages/contracts/src/agentSurface/listing.ts` (`AgentToolListing`)
//!
//! Secret invariant:
//! - Persisted/wire [McpServerConfig] stores ONLY [McpSecretSlot] metadata (never raw secret
//!   values).
//! - Write-only [McpServerInput] / [McpSecretInput] carry secrets from the UI to the host only;
//!   their `Debug` output is redacted and deserialization errors are fixed strings that never echo
//!   offending input.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::connector::{BotConnectorBindings, ConnectorAccessLevel};

mod project;
pub use project::{
    ProjectMcpServerEntry, contains_unresolved_secret_placeholder, merge_project_mcp_servers,
    parse_project_mcp_overrides,
};

/// Redacted sentinel matching GOAT v1 `SECRET_REDACTED` (`"••••••"` — six U+2022 bullets).
/// Resubmitting this sentinel on edit preserves the existing stored secret in `FileSecretStore`.
pub const SECRET_REDACTED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// `GlobalSkillEntry.scope` for host-managed global skills (v1 `GOAT_SKILL_SCOPE`).
pub const GOAT_SKILL_SCOPE: &str = "goat";

/// Prefix for global skill names (`goat:<folder>`, v1 `GOAT_SKILL_NAME_PREFIX`).
pub const GOAT_SKILL_NAME_PREFIX: &str = "goat:";

/// Built-in MCP server name that external MCP servers may never claim (case-insensitive).
pub const RESERVED_MCP_SERVER_NAME: &str = "goat";

/// User-facing rejection message when an external MCP server claims the reserved `"goat"` name.
pub const RESERVED_MCP_SERVER_NAME_ERROR: &str =
    "The name 'goat' is reserved for GOAT's built-in MCP server.";

/// What `tools/list` shows agents (v1 `AgentToolListing`, `agentSurface/listing.ts:7-8`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolListing {
    #[default]
    Core,
    Full,
    CoreEval,
}

/// Built-in skills shipped with GOAT (v1 `BuiltInSkillName`, `builtinSkills.ts:10-16`, plus the
/// GOAT 2 `code-mode`, `phone-use` and `artifacts` skills). `goat2-host-skills`
/// `BUILT_IN_SKILL_REGISTRY` holds one entry per variant.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum BuiltInSkillName {
    ComputerUse,
    Browser,
    ScreenCode,
    GoatDiscipline,
    GoatDocs,
    CodeMode,
    PhoneUse,
    Artifacts,
}

/// Where an external MCP server's secret value is stored on the host.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum McpSecretSource {
    /// Stored directly in the host's owner-only `FileSecretStore`.
    #[default]
    Stored,
    /// Backed by a P3-V `SecretReference` (e.g. 1Password `op://...`) persisted in `FileSecretStore`.
    Reference,
    /// Backed by a host-managed opaque `secretRef` (e.g. a `secret_envelopes/2` bound MCP env
    /// secret) resolved strictly at subprocess spawn time.
    SecretRef,
}

fn default_true() -> bool {
    true
}

/// Redacted metadata for one external MCP server `env` or HTTP `header` secret.
///
/// Structurally incapable of holding raw secret bytes: `settings.json` and `HostFrame::Settings`
/// carry this metadata only, while secret bytes live exclusively in `FileSecretStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpSecretSlot {
    /// Always `true` for a configured key whose value is persisted in `FileSecretStore`.
    #[serde(default = "default_true")]
    pub has_value: bool,
    /// Whether the stored secret is a raw value or a P3-V `SecretReference`.
    #[serde(default)]
    pub source: McpSecretSource,
    /// When `source` is `reference`, the non-secret provider slug (e.g. `"1password"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reference_provider: Option<String>,
}

impl Default for McpSecretSlot {
    fn default() -> Self {
        Self {
            has_value: true,
            source: McpSecretSource::Stored,
            reference_provider: None,
        }
    }
}

/// Persisted and wire representation of one external MCP server (`HostSettings.mcp_servers`).
///
/// Never carries raw `env` or `headers` secret values — only [McpSecretSlot] metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub enum McpServerConfig {
    Stdio {
        #[serde(default = "default_true")]
        enabled: bool,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, McpSecretSlot>,
    },
    Http {
        #[serde(default = "default_true")]
        enabled: bool,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, McpSecretSlot>,
    },
}

/// Write-only secret value submitted in `UpsertMcpServer`.
///
/// `Debug` is redacted and deserialization errors are fixed strings so secret material is never
/// printed or echoed.
#[derive(Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpSecretInput {
    /// Preserve the existing stored secret for this key.
    Keep,
    /// Write a new secret value (or preserve existing when equal to [SECRET_REDACTED]).
    Value { value: String },
    /// Store a P3-V [crate::SecretReference] (e.g. `op://...`) for this key.
    Reference { reference: crate::SecretReference },
    /// Bind an opaque host `secretRef` resolved strictly at child spawn time.
    SecretRef {
        #[serde(rename = "secretRef")]
        secret_ref: String,
    },
}

impl std::fmt::Debug for McpSecretInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Keep => f.write_str("McpSecretInput::Keep"),
            Self::Value { .. } => f.write_str("McpSecretInput::Value(<redacted>)"),
            Self::Reference { reference } => {
                write!(
                    f,
                    "McpSecretInput::Reference({}, <redacted>)",
                    reference.provider
                )
            }
            Self::SecretRef { .. } => f.write_str("McpSecretInput::SecretRef(<redacted>)"),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawMcpSecretInput {
    Keep,
    Value {
        value: String,
    },
    Reference {
        reference: crate::SecretReference,
    },
    SecretRef {
        #[serde(rename = "secretRef")]
        secret_ref: String,
    },
}

impl<'de> Deserialize<'de> for McpSecretInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawMcpSecretInput::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "invalid MCP secret input: expected kind keep, value, reference, or secret_ref",
            )
        })?;
        Ok(match raw {
            RawMcpSecretInput::Keep => Self::Keep,
            RawMcpSecretInput::Value { value } => Self::Value { value },
            RawMcpSecretInput::Reference { reference } => Self::Reference { reference },
            RawMcpSecretInput::SecretRef { secret_ref } => Self::SecretRef { secret_ref },
        })
    }
}

/// Write-only external MCP server payload submitted in `ClientFrame::UpsertMcpServer`.
///
/// `Debug` redacts all `env` and `headers` values; deserialization failures return a fixed error
/// string so secret inputs are never echoed.
#[derive(Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpServerInput {
    Stdio {
        #[serde(default = "default_true")]
        enabled: bool,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, McpSecretInput>,
    },
    Http {
        #[serde(default = "default_true")]
        enabled: bool,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, McpSecretInput>,
    },
}

impl std::fmt::Debug for McpServerInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stdio {
                enabled,
                command,
                args,
                env,
            } => {
                let redacted_env: BTreeMap<&str, &str> = env
                    .iter()
                    .map(|(k, v)| {
                        let tag = match v {
                            McpSecretInput::Keep => "<keep>",
                            McpSecretInput::Value { .. } => "<redacted>",
                            McpSecretInput::Reference { .. } => "<reference:redacted>",
                            McpSecretInput::SecretRef { .. } => "<secret_ref:redacted>",
                        };
                        (k.as_str(), tag)
                    })
                    .collect();
                f.debug_struct("McpServerInput::Stdio")
                    .field("enabled", enabled)
                    .field("command", command)
                    .field("args", args)
                    .field("env", &redacted_env)
                    .finish()
            }
            Self::Http {
                enabled,
                url,
                headers,
            } => {
                let redacted_headers: BTreeMap<&str, &str> = headers
                    .iter()
                    .map(|(k, v)| {
                        let tag = match v {
                            McpSecretInput::Keep => "<keep>",
                            McpSecretInput::Value { .. } => "<redacted>",
                            McpSecretInput::Reference { .. } => "<reference:redacted>",
                            McpSecretInput::SecretRef { .. } => "<secret_ref:redacted>",
                        };
                        (k.as_str(), tag)
                    })
                    .collect();
                f.debug_struct("McpServerInput::Http")
                    .field("enabled", enabled)
                    .field("url", url)
                    .field("headers", &redacted_headers)
                    .finish()
            }
        }
    }
}

// Accept the external inverse flag only on read. Either opt-out wins, and all
// writers (including older clients) continue to see a single canonical enabled bit.
#[derive(Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case", deny_unknown_fields)]
#[serde(bound(deserialize = "Secret: Deserialize<'de>"))]
enum RawMcpServer<Secret> {
    Stdio {
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default)]
        disabled: bool,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, Secret>,
    },
    Http {
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default)]
        disabled: bool,
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, Secret>,
    },
}

impl<'de> Deserialize<'de> for McpServerInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawMcpServer::<McpSecretInput>::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "invalid MCP server input: expected stdio or http transport with valid fields",
            )
        })?;
        Ok(match raw {
            RawMcpServer::Stdio {
                enabled,
                disabled,
                command,
                args,
                env,
            } => Self::Stdio {
                enabled: enabled && !disabled,
                command,
                args,
                env,
            },
            RawMcpServer::Http {
                enabled,
                disabled,
                url,
                headers,
            } => Self::Http {
                enabled: enabled && !disabled,
                url,
                headers,
            },
        })
    }
}

impl<'de> Deserialize<'de> for McpServerConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(
            match RawMcpServer::<McpSecretSlot>::deserialize(deserializer)? {
                RawMcpServer::Stdio {
                    enabled,
                    disabled,
                    command,
                    args,
                    env,
                } => Self::Stdio {
                    enabled: enabled && !disabled,
                    command,
                    args,
                    env,
                },
                RawMcpServer::Http {
                    enabled,
                    disabled,
                    url,
                    headers,
                } => Self::Http {
                    enabled: enabled && !disabled,
                    url,
                    headers,
                },
            },
        )
    }
}

/// How GOAT authenticates to one external HTTP MCP server. The two exclude each other: a server never gets a token next
/// to, or in place of, the header a person configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpHttpAuthMode {
    /// The server has its own `Authorization` header. A stored sign-in is kept but not used.
    StaticHeader,
    /// GOAT may sign in and send the access token.
    OAuth,
}

impl McpServerConfig {
    /// The auth mode of an HTTP server; None for a stdio server.
    pub fn http_auth_mode(&self) -> Option<McpHttpAuthMode> {
        let Self::Http { headers, .. } = self else {
            return None;
        };
        let own_header = headers
            .keys()
            .any(|name| name.eq_ignore_ascii_case("authorization"));
        Some(if own_header {
            McpHttpAuthMode::StaticHeader
        } else {
            McpHttpAuthMode::OAuth
        })
    }
}

/// The tools of one external MCP server that a session may call. It has no default, so every reader decides what a missing
/// limit means, and an empty list always means no tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionScope {
    /// No limit is set.
    All,
    /// Exactly these names. Empty: no tool at all.
    Only(BTreeSet<String>),
}

impl SessionScope {
    /// The scope that allows nothing.
    pub fn none() -> Self {
        Self::Only(BTreeSet::new())
    }

    /// A missing list sets no limit; `[]` allows nothing. A name with a wildcard matches nothing, as in the
    /// connector policy.
    pub fn from_allowlist(names: Option<&[String]>) -> Self {
        match names {
            None => Self::All,
            Some(names) => Self::Only(
                names
                    .iter()
                    .filter(|name| !name.trim().is_empty() && !name.contains(['*', '?']))
                    .cloned()
                    .collect(),
            ),
        }
    }

    /// The scope of a session under its bot's `bindings` on `server`, for the account it uses (None: the default one).
    /// Read-only access needs `tools_verified`: without a checked tool list nothing says which tools only read, so it
    /// allows none.
    pub fn on_server(
        bindings: Option<&BotConnectorBindings>,
        server: &str,
        account_id: Option<&str>,
        tools_verified: bool,
    ) -> Self {
        let Some(bindings) = bindings else {
            return Self::All;
        };
        let grant = bindings.connectors.get(server);
        let access = grant.map_or(bindings.default_access, |g| g.access);
        if !Self::opens_server(Some(bindings), server, account_id)
            || (access == ConnectorAccessLevel::ReadOnly && !tools_verified)
        {
            return Self::none();
        }
        Self::from_allowlist(grant.and_then(|g| g.allowed_tools.as_deref()))
    }

    /// Whether `bindings` let a session send `server` anything at all with this account, tool call or not.
    pub fn opens_server(
        bindings: Option<&BotConnectorBindings>,
        server: &str,
        account_id: Option<&str>,
    ) -> bool {
        let Some(bindings) = bindings else {
            return true;
        };
        let grant = bindings.connectors.get(server);
        grant.map_or(bindings.default_access, |g| g.access) != ConnectorAccessLevel::Off
            && grant
                .and_then(|g| g.allowed_accounts.as_ref())
                .is_none_or(|allowed| allowed.iter().any(|a| a == account_id.unwrap_or("default")))
    }

    /// Whether `tool`, exactly as named in the call, may be called.
    pub fn allows(&self, tool: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(names) => names.contains(tool),
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }
}

/// Origin root that provided a discovered skill, ordered by resolution precedence:
/// `workspace` > `goat` > `antigravity` > `codex` > `claude` > `agents` > `builtin`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    Workspace,
    Goat,
    Antigravity,
    Codex,
    Claude,
    Agents,
    Builtin,
}

impl SkillSource {
    /// Wire/scope string for this source (`"workspace"`, `"goat"`, `"antigravity"`, `"codex"`,
    /// `"claude"`, `"agents"`, or `"builtin"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Goat => GOAT_SKILL_SCOPE,
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Agents => "agents",
            Self::Builtin => "builtin",
        }
    }
}

/// One discovered skill across workspace, host-managed `<dataDir>/skills`, user-global skill
/// roots, or named built-in skills (v1 `ServerProviderSkill` shape, backward-compatible).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSkillEntry {
    /// Skill identifier (`goat:<folder>` for host-managed `<dataDir>/skills`, `<folder>` for
    /// workspace / user-global / built-in skills).
    pub name: String,
    /// Absolute directory path (`<root>/<folder>`), or virtual path (`goat:builtin/<name>`) for
    /// built-in skills.
    pub path: String,
    /// Scope string (`"goat"` for host-managed `<dataDir>/skills`; `"workspace"`, `"antigravity"`,
    /// `"codex"`, `"claude"`, `"agents"`, or `"builtin"` for other roots).
    pub scope: String,
    /// `true` unless disabled in `HostSettings.disabled_global_skills` (or
    /// `disabled_built_in_skills` for built-in skills), matching `read_for_turn_with_roots`.
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_invocation_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_invocable: Option<bool>,
    /// Origin root category (`workspace` | `goat` | `antigravity` | `codex` | `claude` | `agents` | `builtin`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SkillSource")]
    pub source: Option<SkillSource>,
    /// Canonical `$` insertion token without the leading `$` (e.g. `"cxc-loop"`,
    /// `"agbrowse-browser"`, `"goat:team-rules"`, `"goat-discipline"`), matching the exact token
    /// resolved on the send path.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub slug: Option<String>,
    /// Canonical realpath of `SKILL.md` for disk skills (`None` for built-in).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub realpath: Option<String>,
    /// Fast deterministic SHA-256 hex prefix (first 16 lowercase hex chars) of `SKILL.md` bytes
    /// (bounded to `MAX_FILE`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub content_hash: Option<String>,
    /// Additional searchable identifiers when non-empty (e.g. folder name `"loop"`, qualified
    /// `"codexclaw:cxc-loop"`, `"codexclaw:loop"`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub aliases: Option<Vec<String>>,
    /// Plugin name if discovered from an enabled Codex or Claude plugin (e.g. `"codexclaw"`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub plugin_name: Option<String>,
    /// Other harness `SkillSource`s that pointed to the exact same canonical `realpath` (symlink)
    /// or identical `(slug, content_hash)` when collapsed.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<SkillSource>")]
    pub also_in: Option<Vec<SkillSource>>,
    /// Canonical harness identifier (e.g. `"codex"`, `"grok"`). A harness without its own
    /// `SkillSource` sends `source: "agents"` plus this, so older readers still decode the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub harness_id: Option<String>,
    /// Other harness identifiers whose skill collapsed onto the same `realpath` or identical
    /// `(slug, content_hash)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub also_in_harnesses: Option<Vec<String>>,
}

/// Result of `rescan_global_skills` and `remove_global_skill`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSkillsInventory {
    pub global_skills_dir: String,
    pub skills: Vec<GlobalSkillEntry>,
}

/// True when `name` starts with `"goat:"`.
pub fn is_goat_skill_name(name: &str) -> bool {
    name.starts_with(GOAT_SKILL_NAME_PREFIX)
}

/// Matches v1 `GlobalSkills` folder regex `^[a-z0-9][a-z0-9-]{0,63}$`.
pub fn is_valid_skill_folder_name(folder: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").expect("skill folder regex"))
        .is_match(folder)
}

/// True when `name` matches the reserved built-in MCP server name `"goat"` (case-insensitive).
pub fn is_reserved_mcp_server_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(RESERVED_MCP_SERVER_NAME)
}

/// Matches v1 `McpServerName` (`^[a-z0-9][a-z0-9-]{0,39}$`).
pub fn is_valid_mcp_server_name(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,39}$").expect("mcp server name regex"))
        .is_match(name)
}

/// Validates an external MCP server name, rejecting reserved `"goat"` (case-insensitive) with
/// [RESERVED_MCP_SERVER_NAME_ERROR].
pub fn validate_mcp_server_name(name: &str) -> Result<(), String> {
    if is_reserved_mcp_server_name(name) {
        return Err(RESERVED_MCP_SERVER_NAME_ERROR.to_owned());
    }
    if !is_valid_mcp_server_name(name) {
        return Err(
            "Name must start with a lowercase letter or number and contain at most 40 lowercase letters, numbers, or hyphens."
                .to_owned(),
        );
    }
    Ok(())
}

/// Maximum length (in bytes/ASCII chars) for an external MCP server environment variable name.
pub const MCP_ENV_KEY_MAX_LEN: usize = 128;

/// Matches v1 `EnvKey` (`^[A-Za-z_][A-Za-z0-9_]*$`), bounded to [MCP_ENV_KEY_MAX_LEN] chars.
pub fn is_valid_env_key(key: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    key.len() <= MCP_ENV_KEY_MAX_LEN
        && RE
            .get_or_init(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").expect("env key regex"))
            .is_match(key)
}

/// True when `value` contains any Unicode/ASCII control character or leading/trailing whitespace.
pub fn has_control_or_outer_whitespace(value: &str) -> bool {
    value.trim() != value || value.chars().any(char::is_control)
}

/// Matches v1 `HeaderName` (`^[A-Za-z0-9-]{1,64}$`).
pub fn is_valid_header_name(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9-]{1,64}$").expect("header name regex"))
        .is_match(name)
}

/// Canonical forbidden HTTP header names (lowercase) and prefixes (`Proxy-*`) for external
/// HTTP MCP server configurations: framing, hop-by-hop, proxy, and gateway-managed MCP headers.
pub const FORBIDDEN_MCP_HTTP_HEADERS: [&str; 10] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "upgrade",
    "mcp-session-id",
    "mcp-protocol-version",
];
pub const FORBIDDEN_MCP_HTTP_HEADER_PREFIXES: [&str; 1] = ["proxy-"];

pub fn is_forbidden_mcp_http_header(name: &str) -> bool {
    let trimmed = name.trim();
    FORBIDDEN_MCP_HTTP_HEADERS
        .iter()
        .any(|f| trimmed.eq_ignore_ascii_case(f))
        || FORBIDDEN_MCP_HTTP_HEADER_PREFIXES.iter().any(|p| {
            trimmed
                .get(..p.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(p))
        })
}

/// Matches v1 `McpServerUrl` authority-userinfo guard (`^[a-z][a-z0-9+.-]*://[^/?#]*@` after
/// trimming, stripping ASCII tab/CR/LF, and normalizing `\` to `/`).
pub fn url_has_raw_userinfo_at(raw: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let normalized: String = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .map(|c| if c == '\\' { '/' } else { c })
        .collect();
    RE.get_or_init(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://[^/?#]*@").expect("userinfo regex"))
        .is_match(&normalized)
}

/// True when `hostname` is a loopback host permitted for `http:` MCP URLs:
/// `"localhost"`, `"[::1]"`, or `127.x.y.z` (matching v1 `McpServerUrl`).
pub fn is_loopback_hostname(hostname: &str) -> bool {
    if hostname.eq_ignore_ascii_case("localhost") || hostname == "[::1]" || hostname == "::1" {
        return true;
    }
    let mut octets = hostname.split('.');
    let Some("127") = octets.next() else {
        return false;
    };
    let rest: Vec<&str> = octets.collect();
    if rest.len() != 3 {
        return false;
    }
    rest.into_iter()
        .all(|part| !part.is_empty() && part.len() <= 3 && part.parse::<u8>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reserved_goat_name_is_rejected_case_insensitively() {
        for name in ["goat", "GOAT", "GoAt", "gOaT"] {
            let err = validate_mcp_server_name(name).unwrap_err();
            assert_eq!(err, RESERVED_MCP_SERVER_NAME_ERROR);
        }
        assert!(validate_mcp_server_name("goat-docs").is_ok());
        assert!(validate_mcp_server_name("linear").is_ok());
        assert!(validate_mcp_server_name("a".repeat(40).as_str()).is_ok());
        assert!(validate_mcp_server_name("a".repeat(41).as_str()).is_err());
        assert!(validate_mcp_server_name("-bad").is_err());
        assert!(validate_mcp_server_name("BadName").is_err());
        assert!(validate_mcp_server_name("bad_name").is_err());
    }

    #[test]
    fn env_key_and_header_name_validation_matches_v1() {
        assert!(is_valid_env_key("API_KEY"));
        assert!(is_valid_env_key("_TOKEN_1"));
        assert!(is_valid_env_key(&"A".repeat(MCP_ENV_KEY_MAX_LEN)));
        assert!(!is_valid_env_key(&"A".repeat(MCP_ENV_KEY_MAX_LEN + 1)));
        assert!(!is_valid_env_key("1BAD"));
        assert!(!is_valid_env_key("BAD-KEY"));
        assert!(!is_valid_env_key(""));

        assert!(!has_control_or_outer_whitespace("npx"));
        assert!(has_control_or_outer_whitespace(" npx"));
        assert!(has_control_or_outer_whitespace("npx "));
        assert!(has_control_or_outer_whitespace("npx\n--flag"));
        assert!(has_control_or_outer_whitespace("https://example.com/\x00"));

        assert!(is_valid_header_name("Authorization"));
        assert!(is_valid_header_name("X-Api-Key-2"));
        assert!(is_valid_header_name(&"a".repeat(64)));
        assert!(!is_valid_header_name(&"a".repeat(65)));
        assert!(!is_valid_header_name("Bad_Header"));
        assert!(!is_valid_header_name("Bad Header"));
        assert!(!is_valid_header_name(""));

        for f in "Host HOST content-length Transfer-Encoding tRaNsFeR-EnCoDiNg Connection Keep-Alive TE Trailer Upgrade Proxy-Authorization proxy-connection Mcp-Session-Id MCP-PROTOCOL-VERSION"
            .split(' ')
        {
            assert!(is_forbidden_mcp_http_header(f), "{f}");
        }
        for ok in "Authorization X-Api-Key X-Tenant User-Agent X-Proxy-For Proxy".split(' ') {
            assert!(!is_forbidden_mcp_http_header(ok), "{ok}");
        }
    }

    #[test]
    fn debug_and_serde_errors_never_leak_mcp_secrets() {
        let stdio = McpServerInput::Stdio {
            enabled: true,
            command: "npx".into(),
            args: vec!["-y".into(), "server".into()],
            env: BTreeMap::from([
                (
                    "API_TOKEN".into(),
                    McpSecretInput::Value {
                        value: "secret-stdio-marker".into(),
                    },
                ),
                (
                    "OP_TOKEN".into(),
                    McpSecretInput::Reference {
                        reference: crate::SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Item/secret-ref-marker".into(),
                        },
                    },
                ),
                ("KEPT".into(), McpSecretInput::Keep),
            ]),
        };
        let http = McpServerInput::Http {
            enabled: true,
            url: "https://mcp.example.com/sse".into(),
            headers: BTreeMap::from([(
                "Authorization".into(),
                McpSecretInput::Value {
                    value: "Bearer secret-http-marker".into(),
                },
            )]),
        };
        let debug_text = format!("{stdio:?} {stdio:#?} {http:?} {http:#?}");
        for marker in [
            "secret-stdio-marker",
            "secret-ref-marker",
            "secret-http-marker",
        ] {
            assert!(!debug_text.contains(marker), "secret leaked: {debug_text}");
        }
        assert!(debug_text.contains("API_TOKEN"));
        assert!(debug_text.contains("Authorization"));

        // Deserialization failures must never echo secret values or unknown keys.
        for (bad, marker) in [
            (
                json!({"transport": "stdio", "command": "npx", "env": {"API_KEY": {"kind": "value", "value": 987654321}}}),
                "987654321",
            ),
            (
                json!({"transport": "http", "url": "https://example.com", "headers": {"Authorization": {"kind": "bogus-marker", "value": "secret-val-marker"}}}),
                "marker",
            ),
            (
                json!({"transport": "stdio", "command": "npx", "secretFieldMarker": "leak-marker"}),
                "marker",
            ),
        ] {
            let err = serde_json::from_value::<McpServerInput>(bad)
                .unwrap_err()
                .to_string();
            assert!(!err.contains(marker), "serde error echoed secret: {err}");
        }
    }

    #[test]
    fn an_empty_tool_list_allows_nothing_and_a_missing_one_everything() {
        use crate::connector::BotConnectorGrant;
        assert!(SessionScope::from_allowlist(None).allows("any"));
        let empty = SessionScope::from_allowlist(Some(&[]));
        assert_eq!(empty, SessionScope::none());
        assert!(!empty.allows("any") && !empty.allows("") && !empty.is_all());
        let wild = SessionScope::from_allowlist(Some(&["*".into(), "read_?".into(), "a".into()]));
        assert!(wild.allows("a"));
        assert!(!wild.allows("*") && !wild.allows("read_x") && !wild.allows(" a"));

        let grant = |access, tools: Option<&[&str]>, accounts: Option<&[&str]>| {
            let owned = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
            BotConnectorBindings {
                default_access: ConnectorAccessLevel::Off,
                policy_version: 1,
                connectors: BTreeMap::from([(
                    "s".to_owned(),
                    BotConnectorGrant {
                        access,
                        allowed_accounts: accounts.map(owned),
                        allowed_tools: tools.map(owned),
                        approval_override: None,
                    },
                )]),
            }
        };
        use ConnectorAccessLevel::{Off, ReadOnly, ReadWrite};
        let on = |b: &BotConnectorBindings, account, verified| {
            SessionScope::on_server(Some(b), "s", account, verified)
        };
        assert!(SessionScope::on_server(None, "s", None, false).is_all());
        assert!(on(&grant(ReadWrite, None, None), None, false).is_all());
        assert_eq!(
            on(&grant(ReadWrite, Some(&[]), None), None, true),
            SessionScope::none()
        );
        assert_eq!(
            on(&grant(Off, None, None), None, true),
            SessionScope::none()
        );
        assert_eq!(
            on(&grant(ReadOnly, None, None), None, false),
            SessionScope::none()
        );
        assert!(on(&grant(ReadOnly, None, None), None, true).is_all());
        let work = grant(ReadWrite, None, Some(&["work"]));
        assert!(on(&work, Some("work"), false).is_all());
        assert_eq!(on(&work, None, false), SessionScope::none());
        // A server the bindings do not name follows their default.
        assert_eq!(
            SessionScope::on_server(Some(&work), "other", None, true),
            SessionScope::none()
        );
    }

    #[test]
    fn an_authorization_header_of_any_case_excludes_a_sign_in() {
        let http = |headers: &[&str]| McpServerConfig::Http {
            enabled: true,
            url: "https://mcp.example.com".into(),
            headers: headers
                .iter()
                .map(|h| ((*h).to_owned(), McpSecretSlot::default()))
                .collect(),
        };
        assert_eq!(http(&[]).http_auth_mode(), Some(McpHttpAuthMode::OAuth));
        assert_eq!(
            http(&["X-Team"]).http_auth_mode(),
            Some(McpHttpAuthMode::OAuth)
        );
        assert_eq!(
            http(&["X-Team", "AUTHORIZATION"]).http_auth_mode(),
            Some(McpHttpAuthMode::StaticHeader)
        );
        let stdio = McpServerConfig::Stdio {
            enabled: true,
            command: "x".into(),
            args: vec![],
            env: BTreeMap::new(),
        };
        assert_eq!(stdio.http_auth_mode(), None);
    }

    #[test]
    fn url_helpers_match_v1_guards() {
        assert!(is_loopback_hostname("localhost"));
        assert!(is_loopback_hostname("127.0.0.1"));
        assert!(is_loopback_hostname("127.0.0.42"));
        assert!(is_loopback_hostname("[::1]"));
        assert!(!is_loopback_hostname("127.0.0.256"));
        assert!(!is_loopback_hostname("192.168.1.1"));
        assert!(!is_loopback_hostname("example.com"));

        assert!(url_has_raw_userinfo_at("https://user:pass@example.com/mcp"));
        assert!(url_has_raw_userinfo_at("https://user@example.com/mcp"));
        assert!(url_has_raw_userinfo_at("https:\\\\user@example.com/mcp"));
        assert!(!url_has_raw_userinfo_at("https://example.com/@org/mcp"));
    }
}
