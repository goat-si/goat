//! External MCP server store & validation (W4-3 Slice 1).
//!
//! Port of GOAT v1 `packages/contracts/src/mcpServers.ts` @ `916b5ccc1b2` validation rules,
//! backed by P3-V [crate::secrets::FileSecretStore] (`<dataDir>/secrets`, mode 0700/0600, atomic
//! temp+rename) and [crate::settings::SettingsStore] (`<dataDir>/settings.json`, metadata +
//! redacted slots only).
//!
//! Secret invariants:
//! - Plaintext `env` and `headers` values NEVER enter `settings.json`, `HostFrame::Settings`,
//!   `Debug` output, logs, or error messages.
//! - Secret files live under `<dataDir>/secrets` using cross-platform safe names with `_`
//!   delimiters (disallowed in `McpServerName`, so sibling names like `foo` vs `foo-env` can never
//!   prefix-collide):
//!   `mcp_server_<name>_{env,header}_b64_<base64url(key)>` (keys <= 64 bytes) or
//!   `mcp_server_<name>_{env,header}_sha256_<hex>` (keys > 64 bytes, keeping filenames safely below
//!   `NAME_MAX`).
//! - Resubmitting `McpSecretInput::Keep` or `SECRET_REDACTED` (`"••••••"`) preserves existing
//!   stored secret bytes.
//! - All `Keep` entries are pre-validated before any secret write; any failure during secret writes
//!   or `settings.json` persistence rolls back every staged secret write in reverse order.
//! - Removing a key, switching transport, or removing a server calls `FileSecretStore::remove` to
//!   delete every stale secret file for that server alone.
//! - Reserved built-in name `"goat"` (case-insensitive) is always rejected.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{
    EngineDriver, HostSettings, McpSecretInput, McpSecretSlot, McpSecretSource, McpServerConfig,
    McpServerInput, RESERVED_MCP_SERVER_NAME, RESERVED_MCP_SERVER_NAME_ERROR, SECRET_REDACTED,
    SecretReference, has_control_or_outer_whitespace, is_loopback_hostname,
    is_reserved_mcp_server_name, is_valid_env_key, is_valid_header_name, is_valid_mcp_server_name,
    url_has_raw_userinfo_at, validate_mcp_server_name,
};
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::secrets::approval_values::{ApprovalValueRegistration, ApprovalValues};
use crate::secrets::{
    FileSecretStore, ReferenceReader, SecretStore, StoreError, read_reference, redact,
};
use crate::settings::SettingsStore;

pub mod lazy;

/// Entry keys longer than this switch to SHA-256 hex in the secret filename so
/// `FileSecretStore::temp_path` (`<name>.bin.<uuid>.tmp`) never hits `NAME_MAX` (255).
const LONG_ENTRY_KEY_BYTES: usize = 64;

/// Minimum trimmed length for an external MCP `env`/`headers` value to be registered in host-wide
/// [ApprovalValues], preventing short or common strings (`"1"`, `"true"`, `"/"`) from poisoning
/// approval prompts across all threads.
const MIN_APPROVAL_SECRET_LEN: usize = 8;

/// Maximum time allowed per external MCP `SecretReference` read at session start so a hanging
/// password-manager reader cannot stall `RunPermit` + `StartSlot` indefinitely.
pub const MCP_SECRET_REFERENCE_TIMEOUT: Duration = Duration::from_secs(15);

/// Deterministic predicate deciding whether a resolved external MCP value should be registered in
/// host-wide [ApprovalValues].
///
/// Requires `value.trim().len() >= 8` and at least one of:
/// - `kind == McpSecretKind::Header` (HTTP headers such as `Authorization` or custom auth headers),
/// - `is_reference == true` (resolved from a P3-V `SecretReference`), or
/// - [redact::is_secret_name]`(key)` (env variable name indicates a secret/token/key/password).
pub fn should_register_approval_secret(
    kind: McpSecretKind,
    key: &str,
    is_reference: bool,
    value: &str,
) -> bool {
    if value.trim().len() < MIN_APPROVAL_SECRET_LEN {
        return false;
    }
    kind == McpSecretKind::Header || is_reference || redact::is_secret_name(key)
}

/// Transport kind supported for an external MCP server by a provider driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum McpTransportKind {
    Stdio,
    Http,
}

/// Supported external MCP server transports for a provider driver kind (GOAT v1
/// `GOAT_MCP_SERVER_SUPPORT`, `packages/contracts/src/mcpServers.ts:76-86` @ `916b5ccc1b2`).
pub fn supported_transports_for_driver_kind(driver_kind: &str) -> &'static [McpTransportKind] {
    match driver_kind {
        "codex" | "claudeAgent" | "cursor" | "opencode" | "muse" | "pi" | "omo" => {
            &[McpTransportKind::Stdio, McpTransportKind::Http]
        }
        "grok" | "antigravity" | "acpRegistry" | "fx" => &[McpTransportKind::Stdio],
        _ => &[],
    }
}

/// Supported external MCP server transports for an [EngineDriver].
pub fn supported_transports_for_driver(driver: &EngineDriver) -> &'static [McpTransportKind] {
    supported_transports_for_driver_kind(driver.driver_kind())
}

/// Provider-facing MCP server key for a configured external MCP server name (GOAT v1
/// `goatMcpProviderName`, `packages/contracts/src/mcpServers.ts:74` @ `916b5ccc1b2`).
pub fn goat_mcp_provider_name(name: &str) -> String {
    format!("{name}_goat")
}

/// Why a configured external MCP server was skipped while resolving a session's MCP bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkipReason {
    Disabled,
    ReservedName,
    InvalidConfig,
    UnsupportedTransport,
    MissingSecret,
    ReferenceUnavailable,
}

impl SkipReason {
    /// Fixed, secret-free human-readable description for logs and diagnostics.
    pub fn message(self) -> &'static str {
        match self {
            Self::Disabled => "External MCP server is disabled.",
            Self::ReservedName => RESERVED_MCP_SERVER_NAME_ERROR,
            Self::InvalidConfig => "External MCP server configuration is invalid.",
            Self::UnsupportedTransport => {
                "External MCP server transport is not supported by this provider driver."
            }
            Self::MissingSecret => "One or more secrets for this external MCP server are missing.",
            Self::ReferenceUnavailable => {
                "A secret reference for this external MCP server could not be resolved."
            }
        }
    }
}

impl std::fmt::Display for SkipReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

/// Diagnostic record for one external MCP server skipped during session resolution.
///
/// `detail` is always a fixed, secret-free message (never secret values or secret references).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedExternalMcpServer {
    pub name: String,
    pub reason: SkipReason,
    pub detail: String,
}

/// External MCP servers resolved for one engine session, paired with [ApprovalValueRegistration]
/// guards that scrub their resolved secrets from approval surfaces while the session lives.
#[derive(Debug)]
pub struct ResolvedExternalMcpBundle {
    pub servers: Vec<ResolvedExternalMcpServer>,
    pub approval_guards: Vec<ApprovalValueRegistration>,
    pub skipped: Vec<SkippedExternalMcpServer>,
}

/// Kind of secret attached to an external MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum McpSecretKind {
    Env,
    Header,
}

impl McpSecretKind {
    fn segment(self) -> &'static str {
        match self {
            Self::Env => "env",
            Self::Header => "header",
        }
    }
}

/// Envelope written into [FileSecretStore] for each external MCP server secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredMcpSecret {
    Value { value: String },
    Reference { provider: String, reference: String },
}

impl std::fmt::Debug for StoredMcpSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Value { .. } => f.write_str("StoredMcpSecret::Value(<redacted>)"),
            Self::Reference { provider, .. } => {
                write!(f, "StoredMcpSecret::Reference({provider}, <redacted>)")
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum McpServerError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("No MCP server named '{0}'.")]
    NotFound(String),
    #[error("Failed to persist MCP server settings: {0}")]
    Settings(String),
    #[error("Failed to persist MCP server secret.")]
    SecretStore(#[from] StoreError),
}

/// The upsert input of `patch_mcp_server`: the stored server with `enabled` replaced (when given)
/// and the named keys dropped; every other key is kept and command, arguments and URL stay as
/// stored. Use with [McpServerStore::upsert_derived] so it reads the config it writes.
pub fn patch_input(
    existing: &McpServerConfig,
    enabled: Option<bool>,
    remove_keys: &[String],
) -> McpServerInput {
    let keep = |slots: &BTreeMap<String, McpSecretSlot>| -> BTreeMap<String, McpSecretInput> {
        slots
            .keys()
            .filter(|key| !remove_keys.contains(key))
            .map(|key| (key.clone(), McpSecretInput::Keep))
            .collect()
    };
    match existing {
        McpServerConfig::Stdio {
            enabled: was,
            command,
            args,
            env,
        } => McpServerInput::Stdio {
            enabled: enabled.unwrap_or(*was),
            command: command.clone(),
            args: args.clone(),
            env: keep(env),
        },
        McpServerConfig::Http {
            enabled: was,
            url,
            headers,
        } => McpServerInput::Http {
            enabled: enabled.unwrap_or(*was),
            url: url.clone(),
            headers: keep(headers),
        },
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Cross-platform safe `FileSecretStore` key name (strictly `[A-Za-z0-9_-]+`, no `:`, `/`, `\`).
///
/// Uses `_` delimiters around `server_name` (which only allows `[a-z0-9-]`), making prefix matches
/// across distinct servers (`foo` vs `foo-env`) structurally impossible.
pub fn secret_store_key(server_name: &str, kind: McpSecretKind, entry_key: &str) -> String {
    if entry_key.len() <= LONG_ENTRY_KEY_BYTES {
        let encoded = URL_SAFE_NO_PAD.encode(entry_key.as_bytes());
        format!("mcp_server_{server_name}_{}_b64_{encoded}", kind.segment())
    } else {
        let hash = sha256_hex(entry_key.as_bytes());
        format!("mcp_server_{server_name}_{}_sha256_{hash}", kind.segment())
    }
}

fn server_secret_prefixes(server_name: &str) -> [String; 2] {
    [
        format!("mcp_server_{server_name}_env_"),
        format!("mcp_server_{server_name}_header_"),
    ]
}

/// Validates an external MCP HTTP server URL using WHATWG URL parsing (matching v1 `McpServerUrl`,
/// `packages/contracts/src/mcpServers.ts:12-34` @ `916b5ccc1b2`):
/// - no leading/trailing whitespace or control characters
/// - `https:` or loopback `http:` (`localhost`, `127.x.y.z`, `[::1]`) only
/// - no username, password, raw authority `@`, `?` query, or `#` fragment
pub fn validate_mcp_server_url(raw: &str) -> Result<(), String> {
    const MSG: &str = "URL must use HTTPS or loopback HTTP (localhost, 127.x.y.z, [::1]), without credentials, query, fragment, control characters, or surrounding whitespace.";
    if has_control_or_outer_whitespace(raw)
        || raw.contains('?')
        || raw.contains('#')
        || url_has_raw_userinfo_at(raw)
    {
        return Err(MSG.to_owned());
    }
    let parsed = Url::parse(raw).map_err(|_| MSG.to_owned())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(MSG.to_owned());
    }
    let Some(host) = parsed.host_str() else {
        return Err(MSG.to_owned());
    };
    if host.is_empty() {
        return Err(MSG.to_owned());
    }
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if is_loopback_hostname(host) => Ok(()),
        _ => Err(MSG.to_owned()),
    }
}

/// Validates external MCP server name and configuration (excluding secret values).
pub fn validate_server_input(name: &str, input: &McpServerInput) -> Result<(), String> {
    validate_mcp_server_name(name)?;
    match input {
        McpServerInput::Stdio { command, env, .. } => {
            if command.trim().is_empty() || has_control_or_outer_whitespace(command) {
                return Err(
                    "Command must not be empty, have surrounding whitespace, or contain control characters."
                        .to_owned(),
                );
            }
            for key in env.keys() {
                if !is_valid_env_key(key) {
                    return Err(redact::redact_diagnostic(&format!(
                        "Invalid environment variable name '{key}'. Must start with a letter or underscore, use letters, numbers, or underscores, and be at most 128 characters."
                    )));
                }
            }
            Ok(())
        }
        McpServerInput::Http { url, headers, .. } => {
            validate_mcp_server_url(url)?;
            for key in headers.keys() {
                if !is_valid_header_name(key) {
                    return Err(redact::redact_diagnostic(&format!(
                        "Invalid HTTP header name '{key}'. Use 1 to 64 letters, numbers, or hyphens."
                    )));
                }
            }
            Ok(())
        }
    }
}

fn rollback_secrets(secrets: &Arc<dyn SecretStore>, rollback: Vec<(String, Option<Vec<u8>>)>) {
    for (store_key, previous) in rollback.into_iter().rev() {
        match previous {
            Some(bytes) => {
                let _ = secrets.set(&store_key, &bytes);
            }
            None => {
                let _ = secrets.remove(&store_key);
            }
        }
    }
}

/// External MCP server store: validates server configs, persists secrets in P3-V
/// [FileSecretStore], and persists redacted metadata in [SettingsStore].
pub struct McpServerStore {
    secrets: Arc<dyn SecretStore>,
}

impl std::fmt::Debug for McpServerStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServerStore")
            .field("directory", &self.secrets.directory())
            .finish()
    }
}

impl McpServerStore {
    pub fn open(data_dir: &Path) -> Result<Self, StoreError> {
        let store = FileSecretStore::open(data_dir.join("secrets"))?;
        Ok(Self {
            secrets: Arc::new(store),
        })
    }

    pub fn with_secret_store(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }

    pub fn secret_store(&self) -> &Arc<dyn SecretStore> {
        &self.secrets
    }

    /// Reads one stored secret for an external MCP server (for Slice 2 engine injection & tests).
    pub fn read_secret(
        &self,
        server_name: &str,
        kind: McpSecretKind,
        entry_key: &str,
    ) -> Result<Option<StoredMcpSecret>, McpServerError> {
        let key = secret_store_key(server_name, kind, entry_key);
        let Some(bytes) = self.secrets.get(&key)? else {
            return Ok(None);
        };
        let parsed: StoredMcpSecret = serde_json::from_slice(&bytes)
            .map_err(|_| StoreError::Read(std::io::Error::other("corrupt stored MCP secret")))?;
        Ok(Some(parsed))
    }

    /// Resolves enabled, valid, driver-supported external MCP servers for one engine session.
    ///
    /// Defense-in-depth against hand-edited `settings.json`:
    /// 1. Rejects reserved built-in `"goat"` (case-insensitive) or colliding `provider_name`.
    /// 2. Rejects invalid server names.
    /// 3. Skips disabled servers.
    /// 4. Skips transports unsupported by `driver.driver_kind()`.
    /// 5. Re-validates `command` / `url` and every `env` / `headers` key name.
    /// 6. Resolves stored values and P3-V `SecretReference`s without ever aborting session start;
    ///    if any key on a server fails resolution, that server alone is skipped and none of its
    ///    partially resolved secrets are registered in `approval_values`.
    /// 7. Registers values on accepted servers that satisfy [should_register_approval_secret] in
    ///    `approval_values` and returns their lifetime guards alongside the resolved servers.
    pub async fn resolve_for_session(
        &self,
        driver: &EngineDriver,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
    ) -> ResolvedExternalMcpBundle {
        self.resolve_for_driver_kind(
            driver.driver_kind(),
            settings,
            secret_reader,
            approval_values,
        )
        .await
    }

    /// Like [Self::resolve_for_session], keyed directly by `EngineDriver::driver_kind()` slug.
    pub async fn resolve_for_driver_kind(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
    ) -> ResolvedExternalMcpBundle {
        self.resolve_for_driver_kind_with_timeout(
            driver_kind,
            settings,
            secret_reader,
            approval_values,
            MCP_SECRET_REFERENCE_TIMEOUT,
            &BTreeSet::new(),
        )
        .await
    }

    /// Like [Self::resolve_for_driver_kind], but the HTTP servers named in `gateway` (those signed
    /// in through the host's MCP OAuth gateway) are resolved even for a driver without HTTP MCP:
    /// the gateway reaches them for it (W4-5).
    pub async fn resolve_for_driver_kind_with_gateway(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        gateway: &BTreeSet<String>,
    ) -> ResolvedExternalMcpBundle {
        self.resolve_for_driver_kind_with_timeout(
            driver_kind,
            settings,
            secret_reader,
            approval_values,
            MCP_SECRET_REFERENCE_TIMEOUT,
            gateway,
        )
        .await
    }

    async fn resolve_for_driver_kind_with_timeout(
        &self,
        driver_kind: &str,
        settings: &HostSettings,
        secret_reader: Option<&dyn ReferenceReader>,
        approval_values: &Arc<ApprovalValues>,
        reference_timeout: Duration,
        gateway: &BTreeSet<String>,
    ) -> ResolvedExternalMcpBundle {
        let supported = supported_transports_for_driver_kind(driver_kind);
        let mut servers = Vec::new();
        let mut approval_guards = Vec::new();
        let mut skipped = Vec::new();

        for (name, config) in &settings.mcp_servers {
            let provider_name = goat_mcp_provider_name(name);
            if is_reserved_mcp_server_name(name)
                || provider_name.eq_ignore_ascii_case(RESERVED_MCP_SERVER_NAME)
            {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::ReservedName,
                    detail: SkipReason::ReservedName.message().to_owned(),
                });
                continue;
            }
            if !is_valid_mcp_server_name(name) {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::InvalidConfig,
                    detail: SkipReason::InvalidConfig.message().to_owned(),
                });
                continue;
            }

            let (enabled, transport_kind) = match config {
                McpServerConfig::Stdio { enabled, .. } => (*enabled, McpTransportKind::Stdio),
                McpServerConfig::Http { enabled, .. } => (*enabled, McpTransportKind::Http),
            };
            if !enabled {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::Disabled,
                    detail: SkipReason::Disabled.message().to_owned(),
                });
                continue;
            }
            let via_gateway = transport_kind == McpTransportKind::Http && gateway.contains(name);
            if !supported.contains(&transport_kind) && !via_gateway {
                skipped.push(SkippedExternalMcpServer {
                    name: name.clone(),
                    reason: SkipReason::UnsupportedTransport,
                    detail: SkipReason::UnsupportedTransport.message().to_owned(),
                });
                continue;
            }

            let (transport, approval_candidates) = match config {
                McpServerConfig::Stdio {
                    command, args, env, ..
                } => {
                    if command.trim().is_empty()
                        || has_control_or_outer_whitespace(command)
                        || args.iter().any(|arg| arg.contains('\0'))
                        || !env.keys().all(|k| is_valid_env_key(k))
                    {
                        skipped.push(SkippedExternalMcpServer {
                            name: name.clone(),
                            reason: SkipReason::InvalidConfig,
                            detail: SkipReason::InvalidConfig.message().to_owned(),
                        });
                        continue;
                    }
                    match self
                        .resolve_secret_entries(
                            name,
                            McpSecretKind::Env,
                            env,
                            secret_reader,
                            reference_timeout,
                        )
                        .await
                    {
                        Ok((resolved_env, candidates)) => (
                            ExternalMcpTransport::Stdio {
                                command: command.clone(),
                                args: args.clone(),
                                env: resolved_env,
                            },
                            candidates,
                        ),
                        Err(reason) => {
                            skipped.push(SkippedExternalMcpServer {
                                name: name.clone(),
                                reason,
                                detail: reason.message().to_owned(),
                            });
                            continue;
                        }
                    }
                }
                McpServerConfig::Http { url, headers, .. } => {
                    if validate_mcp_server_url(url).is_err()
                        || !headers.keys().all(|k| is_valid_header_name(k))
                    {
                        skipped.push(SkippedExternalMcpServer {
                            name: name.clone(),
                            reason: SkipReason::InvalidConfig,
                            detail: SkipReason::InvalidConfig.message().to_owned(),
                        });
                        continue;
                    }
                    match self
                        .resolve_secret_entries(
                            name,
                            McpSecretKind::Header,
                            headers,
                            secret_reader,
                            reference_timeout,
                        )
                        .await
                    {
                        Ok((resolved_headers, candidates)) => (
                            ExternalMcpTransport::Http {
                                url: url.clone(),
                                headers: resolved_headers,
                            },
                            candidates,
                        ),
                        Err(reason) => {
                            skipped.push(SkippedExternalMcpServer {
                                name: name.clone(),
                                reason,
                                detail: reason.message().to_owned(),
                            });
                            continue;
                        }
                    }
                }
            };

            let resolved = ResolvedExternalMcpServer {
                name: name.clone(),
                provider_name,
                transport,
            };
            for secret in &approval_candidates {
                if let Some(guard) = approval_values.register(secret) {
                    approval_guards.push(guard);
                }
            }
            servers.push(resolved);
        }

        ResolvedExternalMcpBundle {
            servers,
            approval_guards,
            skipped,
        }
    }

    async fn resolve_secret_entries(
        &self,
        server_name: &str,
        kind: McpSecretKind,
        slots: &BTreeMap<String, McpSecretSlot>,
        secret_reader: Option<&dyn ReferenceReader>,
        reference_timeout: Duration,
    ) -> Result<(BTreeMap<String, String>, Vec<String>), SkipReason> {
        let mut resolved = BTreeMap::new();
        let mut approval_candidates = Vec::new();
        for (key, slot) in slots {
            if !slot.has_value {
                return Err(SkipReason::MissingSecret);
            }
            let stored = match self.read_secret(server_name, kind, key) {
                Ok(Some(secret)) => secret,
                Ok(None) | Err(_) => return Err(SkipReason::MissingSecret),
            };
            let (value, is_reference) = match stored {
                StoredMcpSecret::Value { value } => (value, false),
                StoredMcpSecret::Reference {
                    provider,
                    reference,
                } => {
                    let Some(reader) = secret_reader else {
                        return Err(SkipReason::ReferenceUnavailable);
                    };
                    let secret_ref = SecretReference {
                        provider,
                        reference,
                    };
                    match tokio::time::timeout(
                        reference_timeout,
                        read_reference(reader, &secret_ref),
                    )
                    .await
                    {
                        Ok(Ok(secret_value)) => {
                            let val = secret_value.into_inner();
                            if val.trim().is_empty() {
                                return Err(SkipReason::ReferenceUnavailable);
                            }
                            (val, true)
                        }
                        Ok(Err(())) | Err(_) => return Err(SkipReason::ReferenceUnavailable),
                    }
                }
            };
            let invalid_value = match kind {
                McpSecretKind::Env => value.contains('\0'),
                McpSecretKind::Header => value.contains(['\r', '\n', '\0']),
            };
            if invalid_value {
                return Err(SkipReason::InvalidConfig);
            }
            if should_register_approval_secret(kind, key, is_reference, &value) {
                approval_candidates.push(value.clone());
            }
            resolved.insert(key.clone(), value);
        }
        Ok((resolved, approval_candidates))
    }

    /// Creates or updates an external MCP server, persisting secret values exclusively in
    /// [FileSecretStore] and redacted metadata in [SettingsStore].
    pub fn upsert(
        &self,
        settings: &SettingsStore,
        name: &str,
        input: McpServerInput,
    ) -> Result<McpServerConfig, McpServerError> {
        validate_server_input(name, &input).map_err(McpServerError::InvalidInput)?;
        self.upsert_derived(settings, name, |_| Ok(input))
    }

    /// Like [Self::upsert], with the input derived from the server's current config under the
    /// same lock that serializes every MCP server write: nothing changes between reading the stored
    /// config and writing the next one (a person on another machine edits from a redacted copy;
    /// the owning host maps it back onto what it stores).
    pub fn upsert_derived(
        &self,
        settings: &SettingsStore,
        name: &str,
        derive: impl FnOnce(Option<&McpServerConfig>) -> Result<McpServerInput, McpServerError>,
    ) -> Result<McpServerConfig, McpServerError> {
        let lock = self.secrets.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        let current_settings = settings.get();
        let existing = current_settings.mcp_servers.get(name);
        let input = derive(existing)?;
        validate_server_input(name, &input).map_err(McpServerError::InvalidInput)?;

        // Phase 1: pre-validate ALL Keep / SECRET_REDACTED entries and build the write plan BEFORE
        // writing a single byte to FileSecretStore.
        let mut active_secret_keys: HashSet<String> = HashSet::new();
        let mut planned_writes: Vec<(String, StoredMcpSecret)> = Vec::new();

        let next_config = match input {
            McpServerInput::Stdio {
                enabled,
                command,
                args,
                env,
            } => {
                let existing_slots = match existing {
                    Some(McpServerConfig::Stdio { env, .. }) => Some(env),
                    _ => None,
                };
                let next_env = self.plan_secrets(
                    name,
                    McpSecretKind::Env,
                    env,
                    existing_slots,
                    &mut active_secret_keys,
                    &mut planned_writes,
                )?;
                McpServerConfig::Stdio {
                    enabled,
                    command,
                    args,
                    env: next_env,
                }
            }
            McpServerInput::Http {
                enabled,
                url,
                headers,
            } => {
                let existing_slots = match existing {
                    Some(McpServerConfig::Http { headers, .. }) => Some(headers),
                    _ => None,
                };
                let next_headers = self.plan_secrets(
                    name,
                    McpSecretKind::Header,
                    headers,
                    existing_slots,
                    &mut active_secret_keys,
                    &mut planned_writes,
                )?;
                McpServerConfig::Http {
                    enabled,
                    url,
                    headers: next_headers,
                }
            }
        };

        // Phase 2: apply all secret writes + settings.json update inside one rollback scope.
        let mut rollback: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        let commit: Result<McpServerConfig, McpServerError> = (|| {
            for (store_key, stored) in planned_writes {
                let previous = self.secrets.get(&store_key)?;
                let encoded = serde_json::to_vec(&stored).map_err(|_| {
                    StoreError::Persist(std::io::Error::other("encode stored MCP secret"))
                })?;
                self.secrets.set(&store_key, &encoded)?;
                rollback.push((store_key, previous));
            }
            settings
                .update(|s| {
                    s.mcp_servers.insert(name.to_owned(), next_config.clone());
                })
                .map_err(|err| McpServerError::Settings(redact::redact_diagnostic(&err)))?;
            Ok(next_config)
        })();

        let next_config = match commit {
            Ok(config) => config,
            Err(err) => {
                rollback_secrets(&self.secrets, rollback);
                return Err(err);
            }
        };

        // Phase 3: remove stale secret files for keys removed or left behind by a transport switch.
        self.remove_stale_secrets_for_server(name, existing, &active_secret_keys)?;
        Ok(next_config)
    }

    /// Removes an external MCP server and deletes every secret file belonging to it.
    pub fn remove(&self, settings: &SettingsStore, name: &str) -> Result<(), McpServerError> {
        validate_mcp_server_name(name).map_err(McpServerError::InvalidInput)?;

        let lock = self.secrets.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        let existing = settings
            .get()
            .mcp_servers
            .get(name)
            .cloned()
            .ok_or_else(|| McpServerError::NotFound(name.to_owned()))?;

        settings
            .update(|s| {
                s.mcp_servers.remove(name);
            })
            .map_err(|err| McpServerError::Settings(redact::redact_diagnostic(&err)))?;

        let keep_none = HashSet::new();
        self.remove_stale_secrets_for_server(name, Some(&existing), &keep_none)?;
        Ok(())
    }

    fn plan_secrets(
        &self,
        server_name: &str,
        kind: McpSecretKind,
        entries: BTreeMap<String, McpSecretInput>,
        existing_slots: Option<&BTreeMap<String, McpSecretSlot>>,
        active_secret_keys: &mut HashSet<String>,
        planned_writes: &mut Vec<(String, StoredMcpSecret)>,
    ) -> Result<BTreeMap<String, McpSecretSlot>, McpServerError> {
        let mut next_slots = BTreeMap::new();
        for (entry_key, input) in entries {
            let store_key = secret_store_key(server_name, kind, &entry_key);
            let is_keep = match &input {
                McpSecretInput::Keep => true,
                McpSecretInput::Value { value } => value == SECRET_REDACTED,
                McpSecretInput::Reference { .. } => false,
            };
            let slot = if is_keep {
                let Some(slot) = existing_slots.and_then(|slots| slots.get(&entry_key)) else {
                    return Err(McpServerError::InvalidInput(format!(
                        "Cannot keep secret for '{entry_key}': no existing secret is stored."
                    )));
                };
                if self.secrets.get(&store_key)?.is_none() {
                    return Err(McpServerError::InvalidInput(format!(
                        "Cannot keep secret for '{entry_key}': stored secret file is missing."
                    )));
                }
                slot.clone()
            } else {
                let (stored, slot) = match input {
                    McpSecretInput::Value { value } => (
                        StoredMcpSecret::Value { value },
                        McpSecretSlot {
                            has_value: true,
                            source: McpSecretSource::Stored,
                            reference_provider: None,
                        },
                    ),
                    McpSecretInput::Reference { reference } => {
                        let provider = reference.provider.clone();
                        (
                            StoredMcpSecret::Reference {
                                provider: reference.provider,
                                reference: reference.reference,
                            },
                            McpSecretSlot {
                                has_value: true,
                                source: McpSecretSource::Reference,
                                reference_provider: Some(provider),
                            },
                        )
                    }
                    McpSecretInput::Keep => unreachable!("handled above"),
                };
                planned_writes.push((store_key.clone(), stored));
                slot
            };
            active_secret_keys.insert(store_key);
            next_slots.insert(entry_key, slot);
        }
        Ok(next_slots)
    }

    fn remove_stale_secrets_for_server(
        &self,
        server_name: &str,
        existing: Option<&McpServerConfig>,
        active_secret_keys: &HashSet<String>,
    ) -> Result<(), McpServerError> {
        let mut stale: HashSet<String> = HashSet::new();
        if let Some(cfg) = existing {
            match cfg {
                McpServerConfig::Stdio { env, .. } => {
                    for key in env.keys() {
                        let store_key = secret_store_key(server_name, McpSecretKind::Env, key);
                        if !active_secret_keys.contains(&store_key) {
                            stale.insert(store_key);
                        }
                    }
                }
                McpServerConfig::Http { headers, .. } => {
                    for key in headers.keys() {
                        let store_key = secret_store_key(server_name, McpSecretKind::Header, key);
                        if !active_secret_keys.contains(&store_key) {
                            stale.insert(store_key);
                        }
                    }
                }
            }
        }
        let prefixes = server_secret_prefixes(server_name);
        if let Ok(names) = self.secrets.names() {
            for stored_name in names {
                if prefixes.iter().any(|p| stored_name.starts_with(p))
                    && !active_secret_keys.contains(&stored_name)
                {
                    stale.insert(stored_name);
                }
            }
        }
        for key in stale {
            self.secrets.remove(&key)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{MCP_ENV_KEY_MAX_LEN, RESERVED_MCP_SERVER_NAME_ERROR, SecretReference};

    #[test]
    fn rejects_reserved_goat_name_and_invalid_urls() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        for reserved in ["goat", "GOAT", "GoAt"] {
            let err = store
                .upsert(
                    &settings,
                    reserved,
                    McpServerInput::Stdio {
                        enabled: true,
                        command: "npx".into(),
                        args: vec![],
                        env: BTreeMap::new(),
                    },
                )
                .unwrap_err();
            assert_eq!(err.to_string(), RESERVED_MCP_SERVER_NAME_ERROR);
        }

        // Valid URLs
        for ok in [
            "https://mcp.linear.app/sse",
            "http://localhost:8080/mcp",
            "http://127.0.0.1:3000/sse",
            "http://127.0.1.2/mcp",
            "http://[::1]:9000/mcp",
        ] {
            assert!(validate_mcp_server_url(ok).is_ok(), "should accept {ok}");
        }

        // Rejected URLs (non-loopback HTTP, credentials, query, fragment, backslash trick,
        // control characters, surrounding whitespace)
        for bad in [
            "http://example.com/mcp",
            "http://192.168.1.5/mcp",
            "https://user:pass@mcp.example.com/sse",
            "https://user@mcp.example.com/sse",
            "https:\\\\user@mcp.example.com/sse",
            "https://mcp.example.com/sse?token=secret",
            "https://mcp.example.com/sse#frag",
            " https://mcp.example.com/sse",
            "https://mcp.example.com/sse ",
            "https://mcp.example.com/sse\n",
            "https://mcp.example.com/\tpath",
            "ftp://mcp.example.com/sse",
            "not-a-url",
        ] {
            let err = validate_mcp_server_url(bad).unwrap_err();
            assert!(!err.contains("pass") && !err.contains("secret"), "{err}");
        }
    }

    #[test]
    fn persists_secrets_in_file_store_preserves_sentinel_and_zero_plaintext_in_settings_json() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        let api_secret = "sk-live-canary-stdio-99999";
        let kept_secret = "sk-live-canary-kept-77777";
        let config = store
            .upsert(
                &settings,
                "filesystem",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "server".into()],
                    env: BTreeMap::from([
                        (
                            "API_KEY".into(),
                            McpSecretInput::Value {
                                value: api_secret.into(),
                            },
                        ),
                        (
                            "KEEP_ME".into(),
                            McpSecretInput::Value {
                                value: kept_secret.into(),
                            },
                        ),
                    ]),
                },
            )
            .unwrap();

        // settings.json must NEVER contain plaintext secrets!
        let settings_json = std::fs::read_to_string(tmp.path().join("settings.json")).unwrap();
        assert!(!settings_json.contains(api_secret), "{settings_json}");
        assert!(!settings_json.contains(kept_secret), "{settings_json}");
        assert!(settings_json.contains("filesystem"));

        // Wire McpServerConfig also has zero plaintext.
        let wire_json = serde_json::to_string(&config).unwrap();
        assert!(!wire_json.contains(api_secret));
        assert!(!wire_json.contains(kept_secret));

        // FileSecretStore holds the real bytes under cross-platform safe filenames.
        assert_eq!(
            store
                .read_secret("filesystem", McpSecretKind::Env, "API_KEY")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: api_secret.into()
            })
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let secret_dir = tmp.path().join("secrets");
            let dir_mode = std::fs::metadata(&secret_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            let key = secret_store_key("filesystem", McpSecretKind::Env, "API_KEY");
            assert!(!key.contains(':') && !key.contains('/') && !key.contains('\\'));
            let file_mode = std::fs::metadata(secret_dir.join(format!("{key}.bin")))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600);
        }

        // Resubmitting redacted sentinel preserves KEEP_ME, updating API_KEY overwrites it,
        // and omitting a third key removes stale files.
        let rotated_secret = "sk-live-canary-rotated-88888";
        store
            .upsert(
                &settings,
                "filesystem",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "server".into()],
                    env: BTreeMap::from([
                        (
                            "API_KEY".into(),
                            McpSecretInput::Value {
                                value: rotated_secret.into(),
                            },
                        ),
                        (
                            "KEEP_ME".into(),
                            McpSecretInput::Value {
                                value: SECRET_REDACTED.into(),
                            },
                        ),
                    ]),
                },
            )
            .unwrap();
        assert_eq!(
            store
                .read_secret("filesystem", McpSecretKind::Env, "KEEP_ME")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: kept_secret.into()
            })
        );
        assert_eq!(
            store
                .read_secret("filesystem", McpSecretKind::Env, "API_KEY")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: rotated_secret.into()
            })
        );

        // Removing a key deletes its secret file immediately.
        store
            .upsert(
                &settings,
                "filesystem",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([("KEEP_ME".into(), McpSecretInput::Keep)]),
                },
            )
            .unwrap();
        assert_eq!(
            store
                .read_secret("filesystem", McpSecretKind::Env, "API_KEY")
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .read_secret("filesystem", McpSecretKind::Env, "KEEP_ME")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: kept_secret.into()
            })
        );

        // Switching transport from stdio to http with a SecretReference deletes old stdio secrets.
        let ref_cfg = store
            .upsert(
                &settings,
                "filesystem",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.example.com/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Mcp/ref-canary-55555".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();
        assert_eq!(
            store
                .read_secret("filesystem", McpSecretKind::Env, "KEEP_ME")
                .unwrap(),
            None
        );
        let settings_after = std::fs::read_to_string(tmp.path().join("settings.json")).unwrap();
        assert!(!settings_after.contains("ref-canary-55555"));
        assert!(!settings_after.contains(kept_secret));
        match ref_cfg {
            McpServerConfig::Http { headers, .. } => {
                assert_eq!(
                    headers["Authorization"],
                    McpSecretSlot {
                        has_value: true,
                        source: McpSecretSource::Reference,
                        reference_provider: Some("1password".into()),
                    }
                );
            }
            _ => panic!("expected http"),
        }

        // Removing the server deletes the remaining header secret file too.
        store.remove(&settings, "filesystem").unwrap();
        assert!(settings.get().mcp_servers.is_empty());
        assert_eq!(
            store
                .read_secret("filesystem", McpSecretKind::Header, "Authorization")
                .unwrap(),
            None
        );
        assert!(store.secret_store().names().unwrap().is_empty());
    }

    #[test]
    fn refuses_keep_sentinel_for_nonexistent_secret_key() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        let err = store
            .upsert(
                &settings,
                "linear",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Value {
                            value: SECRET_REDACTED.into(),
                        },
                    )]),
                },
            )
            .unwrap_err();
        assert!(matches!(err, McpServerError::InvalidInput(_)));
        assert!(settings.get().mcp_servers.is_empty());
    }

    #[test]
    fn editing_or_removing_server_never_wipes_hyphen_prefixed_sibling_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        let add_stdio = |name: &str, secret: &str| {
            store
                .upsert(
                    &settings,
                    name,
                    McpServerInput::Stdio {
                        enabled: true,
                        command: "npx".into(),
                        args: vec![],
                        env: BTreeMap::from([(
                            "TOKEN".into(),
                            McpSecretInput::Value {
                                value: secret.into(),
                            },
                        )]),
                    },
                )
                .unwrap();
        };
        let add_http = |name: &str, secret: &str| {
            store
                .upsert(
                    &settings,
                    name,
                    McpServerInput::Http {
                        enabled: true,
                        url: "https://mcp.example.com/sse".into(),
                        headers: BTreeMap::from([(
                            "Authorization".into(),
                            McpSecretInput::Value {
                                value: secret.into(),
                            },
                        )]),
                    },
                )
                .unwrap();
        };

        add_stdio("foo", "secret-foo");
        add_stdio("foo-env", "secret-foo-env");
        add_stdio("foo-env-prod", "secret-foo-env-prod");
        add_http("foo-header-prod", "secret-foo-header-prod");

        // Edit "foo" (dropping its env var) -> sibling servers' secrets must remain intact!
        store
            .upsert(
                &settings,
                "foo",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::new(),
                },
            )
            .unwrap();
        assert_eq!(
            store
                .read_secret("foo", McpSecretKind::Env, "TOKEN")
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .read_secret("foo-env", McpSecretKind::Env, "TOKEN")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "secret-foo-env".into()
            })
        );
        assert_eq!(
            store
                .read_secret("foo-env-prod", McpSecretKind::Env, "TOKEN")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "secret-foo-env-prod".into()
            })
        );
        assert_eq!(
            store
                .read_secret("foo-header-prod", McpSecretKind::Header, "Authorization")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "secret-foo-header-prod".into()
            })
        );

        // Remove "foo" -> sibling servers' secrets must STILL remain intact!
        store.remove(&settings, "foo").unwrap();
        assert_eq!(
            store
                .read_secret("foo-env", McpSecretKind::Env, "TOKEN")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "secret-foo-env".into()
            })
        );
        assert_eq!(
            store
                .read_secret("foo-env-prod", McpSecretKind::Env, "TOKEN")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "secret-foo-env-prod".into()
            })
        );
        assert_eq!(
            store
                .read_secret("foo-header-prod", McpSecretKind::Header, "Authorization")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "secret-foo-header-prod".into()
            })
        );
    }

    #[test]
    fn invalid_keep_on_second_key_preserves_first_key_and_leaves_no_orphans() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        store
            .upsert(
                &settings,
                "linear",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([(
                        "AAA_KEY".into(),
                        McpSecretInput::Value {
                            value: "original-aaa".into(),
                        },
                    )]),
                },
            )
            .unwrap();

        // Key #1 (AAA_KEY) tries to overwrite, key #2 (BBB_MISSING) fails Keep, key #3 (CCC_NEW) is new.
        // Pre-validation must reject BEFORE any write so AAA_KEY stays "original-aaa" and CCC_NEW is never created.
        let err = store
            .upsert(
                &settings,
                "linear",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([
                        (
                            "AAA_KEY".into(),
                            McpSecretInput::Value {
                                value: "clobbered-aaa".into(),
                            },
                        ),
                        ("BBB_MISSING".into(), McpSecretInput::Keep),
                        (
                            "CCC_NEW".into(),
                            McpSecretInput::Value {
                                value: "orphan-ccc".into(),
                            },
                        ),
                    ]),
                },
            )
            .unwrap_err();
        assert!(matches!(err, McpServerError::InvalidInput(_)));
        assert_eq!(
            store
                .read_secret("linear", McpSecretKind::Env, "AAA_KEY")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "original-aaa".into()
            })
        );
        assert_eq!(
            store
                .read_secret("linear", McpSecretKind::Env, "CCC_NEW")
                .unwrap(),
            None
        );
        assert_eq!(store.secret_store().names().unwrap().len(), 1);
    }

    #[test]
    fn failing_settings_update_rolls_back_secret_writes_and_restores_previous_bytes() {
        // Case A: frozen version-2 settings.json refuses update -> newly staged secret is rolled back.
        let frozen_tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            frozen_tmp.path().join("settings.json"),
            r#"{"version":2,"settings":{}}"#,
        )
        .unwrap();
        let frozen_settings = SettingsStore::open(frozen_tmp.path());
        let frozen_store = McpServerStore::open(frozen_tmp.path()).unwrap();
        let err = frozen_store
            .upsert(
                &frozen_settings,
                "linear",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Value {
                            value: "should-be-rolled-back".into(),
                        },
                    )]),
                },
            )
            .unwrap_err();
        assert!(matches!(err, McpServerError::Settings(_)));
        assert!(frozen_store.secret_store().names().unwrap().is_empty());

        // Case B: editing an existing server when settings.json write fails -> old secret bytes
        // are restored and brand-new keys are removed.
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();
        store
            .upsert(
                &settings,
                "linear",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Value {
                            value: "old-token-bytes".into(),
                        },
                    )]),
                },
            )
            .unwrap();

        // Force SettingsStore::update's temp file write (`settings.json.tmp`) to fail deterministically.
        let blocker = tmp.path().join("settings.json.tmp");
        std::fs::create_dir(&blocker).unwrap();

        let err = store
            .upsert(
                &settings,
                "linear",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([
                        (
                            "Authorization".into(),
                            McpSecretInput::Value {
                                value: "new-token-bytes".into(),
                            },
                        ),
                        (
                            "X-Extra".into(),
                            McpSecretInput::Value {
                                value: "extra-orphan".into(),
                            },
                        ),
                    ]),
                },
            )
            .unwrap_err();
        std::fs::remove_dir(&blocker).unwrap();
        assert!(matches!(err, McpServerError::Settings(_)));
        assert_eq!(
            store
                .read_secret("linear", McpSecretKind::Header, "Authorization")
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "old-token-bytes".into()
            })
        );
        assert_eq!(
            store
                .read_secret("linear", McpSecretKind::Header, "X-Extra")
                .unwrap(),
            None
        );
        assert_eq!(store.secret_store().names().unwrap().len(), 1);
    }

    #[test]
    fn rejects_control_chars_outer_whitespace_and_handles_max_len_env_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        for bad_cmd in ["", "   ", " npx", "npx ", "npx\n--bad", "npx\x00"] {
            let err = store
                .upsert(
                    &settings,
                    "cmd-check",
                    McpServerInput::Stdio {
                        enabled: true,
                        command: bad_cmd.into(),
                        args: vec![],
                        env: BTreeMap::new(),
                    },
                )
                .unwrap_err();
            assert!(
                matches!(err, McpServerError::InvalidInput(_)),
                "{bad_cmd:?}"
            );
        }

        // 128-char EnvKey succeeds via SHA-256 filename fallback without hitting NAME_MAX.
        let max_key = "A".repeat(MCP_ENV_KEY_MAX_LEN);
        store
            .upsert(
                &settings,
                "long-key-server",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([(
                        max_key.clone(),
                        McpSecretInput::Value {
                            value: "long-key-secret".into(),
                        },
                    )]),
                },
            )
            .unwrap();
        let stored_filename = secret_store_key("long-key-server", McpSecretKind::Env, &max_key);
        assert!(stored_filename.contains("_sha256_"), "{stored_filename}");
        assert!(stored_filename.len() < 160, "{stored_filename}");
        assert_eq!(
            store
                .read_secret("long-key-server", McpSecretKind::Env, &max_key)
                .unwrap(),
            Some(StoredMcpSecret::Value {
                value: "long-key-secret".into()
            })
        );

        // 129-char EnvKey is rejected cleanly.
        let too_long_key = "A".repeat(MCP_ENV_KEY_MAX_LEN + 1);
        let err = store
            .upsert(
                &settings,
                "long-key-server",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([(
                        too_long_key,
                        McpSecretInput::Value {
                            value: "nope".into(),
                        },
                    )]),
                },
            )
            .unwrap_err();
        assert!(matches!(err, McpServerError::InvalidInput(_)));
    }

    struct MockReferenceReader {
        answers: BTreeMap<(String, String), Result<String, ()>>,
    }

    #[async_trait::async_trait]
    impl ReferenceReader for MockReferenceReader {
        async fn read(
            &self,
            reference: &SecretReference,
        ) -> Result<crate::secrets::SecretValue, ()> {
            match self
                .answers
                .get(&(reference.provider.clone(), reference.reference.clone()))
            {
                Some(Ok(val)) => Ok(crate::secrets::SecretValue::new(val.clone())),
                _ => Err(()),
            }
        }
    }

    #[tokio::test]
    async fn resolve_respects_v1_driver_support_matrix() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        store
            .upsert(
                &settings,
                "fs",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "server-fs".into()],
                    env: BTreeMap::new(),
                },
            )
            .unwrap();
        store
            .upsert(
                &settings,
                "linear",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::new(),
                },
            )
            .unwrap();

        let host_settings = settings.get();
        let approval_values = Arc::new(ApprovalValues::default());

        // codex, claudeAgent, cursor -> stdio + http
        for driver in [
            EngineDriver::Codex,
            EngineDriver::ClaudeAgent,
            EngineDriver::Cursor,
        ] {
            let bundle = store
                .resolve_for_session(&driver, &host_settings, None, &approval_values)
                .await;
            let names: Vec<(&str, &str)> = bundle
                .servers
                .iter()
                .map(|s| (s.name.as_str(), s.provider_name.as_str()))
                .collect();
            assert_eq!(
                names,
                vec![("fs", "fs_goat"), ("linear", "linear_goat")],
                "{driver:?}"
            );
            assert!(bundle.skipped.is_empty(), "{driver:?}");
        }

        // grok, antigravity, acpRegistry, fx -> stdio only
        for driver in [
            EngineDriver::Grok,
            EngineDriver::Antigravity,
            EngineDriver::AcpRegistry {
                agent_id: "kimi".into(),
            },
            EngineDriver::Fx,
        ] {
            let bundle = store
                .resolve_for_session(&driver, &host_settings, None, &approval_values)
                .await;
            let names: Vec<&str> = bundle.servers.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, vec!["fs"], "{driver:?}");
            assert_eq!(bundle.skipped.len(), 1, "{driver:?}");
            assert_eq!(bundle.skipped[0].name, "linear");
            assert_eq!(bundle.skipped[0].reason, SkipReason::UnsupportedTransport);

            // W4-5: an HTTP server signed in through the host OAuth gateway resolves for them too.
            let gateway: BTreeSet<String> = ["linear".to_owned()].into();
            let bundle = store
                .resolve_for_driver_kind_with_gateway(
                    driver.driver_kind(),
                    &host_settings,
                    None,
                    &approval_values,
                    &gateway,
                )
                .await;
            let names: Vec<&str> = bundle.servers.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, vec!["fs", "linear"], "{driver:?}");
            assert!(bundle.skipped.is_empty(), "{driver:?}");
        }

        // opencode, muse, pi, omo -> stdio + http
        for driver in [
            EngineDriver::Opencode,
            EngineDriver::Muse,
            EngineDriver::Pi,
            EngineDriver::Omo,
        ] {
            let bundle = store
                .resolve_for_session(&driver, &host_settings, None, &approval_values)
                .await;
            let names: Vec<(&str, &str)> = bundle
                .servers
                .iter()
                .map(|s| (s.name.as_str(), s.provider_name.as_str()))
                .collect();
            assert_eq!(
                names,
                vec![("fs", "fs_goat"), ("linear", "linear_goat")],
                "{driver:?}"
            );
            assert!(bundle.skipped.is_empty(), "{driver:?}");
        }

        // Unknown driver kind -> none
        let unknown = store
            .resolve_for_driver_kind("futureDriver", &host_settings, None, &approval_values)
            .await;
        assert!(unknown.servers.is_empty());
        assert_eq!(unknown.skipped.len(), 2);
        assert!(
            unknown
                .skipped
                .iter()
                .all(|s| s.reason == SkipReason::UnsupportedTransport)
        );
    }

    #[tokio::test]
    async fn resolve_defense_in_depth_rejects_hand_edited_reserved_and_invalid_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let store = McpServerStore::open(tmp.path()).unwrap();
        let approval_values = Arc::new(ApprovalValues::default());

        let mut host_settings = HostSettings::default();
        // Hand-edited reserved names ("goat", "GOAT") must always be skipped with ReservedName.
        for reserved in ["goat", "GOAT"] {
            host_settings.mcp_servers.insert(
                reserved.into(),
                McpServerConfig::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::new(),
                },
            );
        }
        // Invalid server name
        host_settings.mcp_servers.insert(
            "Bad_Name".into(),
            McpServerConfig::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        );
        // Disabled server
        host_settings.mcp_servers.insert(
            "disabled-srv".into(),
            McpServerConfig::Stdio {
                enabled: false,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        );
        // Invalid command (leading whitespace / control char)
        host_settings.mcp_servers.insert(
            "bad-cmd".into(),
            McpServerConfig::Stdio {
                enabled: true,
                command: " npx\n".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        );
        // Invalid env key
        host_settings.mcp_servers.insert(
            "bad-env-key".into(),
            McpServerConfig::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([("1INVALID-KEY".into(), McpSecretSlot::default())]),
            },
        );
        // Invalid URL (non-loopback HTTP)
        host_settings.mcp_servers.insert(
            "bad-url".into(),
            McpServerConfig::Http {
                enabled: true,
                url: "http://evil.example.com/mcp".into(),
                headers: BTreeMap::new(),
            },
        );
        // Invalid header name
        host_settings.mcp_servers.insert(
            "bad-header".into(),
            McpServerConfig::Http {
                enabled: true,
                url: "https://mcp.example.com/sse".into(),
                headers: BTreeMap::from([("Bad Header".into(), McpSecretSlot::default())]),
            },
        );
        // Valid sibling still resolves cleanly
        host_settings.mcp_servers.insert(
            "good-fs".into(),
            McpServerConfig::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "server".into()],
                env: BTreeMap::new(),
            },
        );

        let bundle = store
            .resolve_for_session(&EngineDriver::Codex, &host_settings, None, &approval_values)
            .await;

        assert_eq!(bundle.servers.len(), 1);
        assert_eq!(bundle.servers[0].name, "good-fs");
        assert_eq!(bundle.servers[0].provider_name, "good-fs_goat");

        let skipped_by_name: BTreeMap<&str, (SkipReason, &str)> = bundle
            .skipped
            .iter()
            .map(|s| (s.name.as_str(), (s.reason, s.detail.as_str())))
            .collect();
        assert_eq!(
            skipped_by_name["goat"],
            (SkipReason::ReservedName, RESERVED_MCP_SERVER_NAME_ERROR)
        );
        assert_eq!(
            skipped_by_name["GOAT"],
            (SkipReason::ReservedName, RESERVED_MCP_SERVER_NAME_ERROR)
        );
        assert_eq!(skipped_by_name["Bad_Name"].0, SkipReason::InvalidConfig);
        assert_eq!(skipped_by_name["disabled-srv"].0, SkipReason::Disabled);
        assert_eq!(skipped_by_name["bad-cmd"].0, SkipReason::InvalidConfig);
        assert_eq!(skipped_by_name["bad-env-key"].0, SkipReason::InvalidConfig);
        assert_eq!(skipped_by_name["bad-url"].0, SkipReason::InvalidConfig);
        assert_eq!(skipped_by_name["bad-header"].0, SkipReason::InvalidConfig);
    }

    #[tokio::test]
    async fn resolve_secrets_references_isolation_and_approval_guard_lifetime() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        let stored_secret = "sk-live-stored-canary-11111";
        let ref_secret = "Bearer op-live-ref-canary-22222";
        let partial_secret = "sk-partial-should-never-register-33333";

        // 1. Accepted stdio server with FileSecretStore value
        store
            .upsert(
                &settings,
                "alpha-stored",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "alpha".into()],
                    env: BTreeMap::from([(
                        "API_KEY".into(),
                        McpSecretInput::Value {
                            value: stored_secret.into(),
                        },
                    )]),
                },
            )
            .unwrap();

        // 2. Accepted http server with SecretReference
        store
            .upsert(
                &settings,
                "beta-ref",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Linear/token".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();

        // 3. Server where first key resolves, second key's secret file was deleted -> skipped,
        //    and first key must NOT be registered in ApprovalValues!
        store
            .upsert(
                &settings,
                "gamma-partial-missing",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([
                        (
                            "A_FIRST".into(),
                            McpSecretInput::Value {
                                value: partial_secret.into(),
                            },
                        ),
                        (
                            "Z_MISSING".into(),
                            McpSecretInput::Value {
                                value: "will-be-deleted".into(),
                            },
                        ),
                    ]),
                },
            )
            .unwrap();
        let missing_store_key =
            secret_store_key("gamma-partial-missing", McpSecretKind::Env, "Z_MISSING");
        store.secret_store().remove(&missing_store_key).unwrap();

        // 4. Server where reference fails to resolve -> skipped with ReferenceUnavailable
        store
            .upsert(
                &settings,
                "delta-bad-ref",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.example.com/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Missing/secret-ref-canary".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();

        let reader = MockReferenceReader {
            answers: BTreeMap::from([(
                ("1password".into(), "op://Vault/Linear/token".into()),
                Ok(ref_secret.into()),
            )]),
        };
        let approval_values = Arc::new(ApprovalValues::default());

        let bundle = store
            .resolve_for_session(
                &EngineDriver::Codex,
                &settings.get(),
                Some(&reader),
                &approval_values,
            )
            .await;

        assert_eq!(bundle.servers.len(), 2);
        assert_eq!(
            bundle.servers[0],
            ResolvedExternalMcpServer {
                name: "alpha-stored".into(),
                provider_name: "alpha-stored_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "alpha".into()],
                    env: BTreeMap::from([("API_KEY".into(), stored_secret.into())]),
                },
            }
        );
        assert_eq!(
            bundle.servers[1],
            ResolvedExternalMcpServer {
                name: "beta-ref".into(),
                provider_name: "beta-ref_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([("Authorization".into(), ref_secret.into())]),
                },
            }
        );

        let skipped: BTreeMap<&str, SkipReason> = bundle
            .skipped
            .iter()
            .map(|s| (s.name.as_str(), s.reason))
            .collect();
        assert_eq!(skipped["gamma-partial-missing"], SkipReason::MissingSecret);
        assert_eq!(skipped["delta-bad-ref"], SkipReason::ReferenceUnavailable);
        // Never leak secret references or values in skipped diagnostics or bundle Debug.
        let bundle_debug = format!("{bundle:?}");
        assert!(!bundle_debug.contains(stored_secret), "{bundle_debug}");
        assert!(!bundle_debug.contains(ref_secret), "{bundle_debug}");
        assert!(
            !bundle_debug.contains("secret-ref-canary"),
            "{bundle_debug}"
        );

        // ApprovalValues scrubs accepted secrets while guards live, and NEVER registered partial
        // secret from the skipped server.
        assert_eq!(
            approval_values.redact(&format!("stored={stored_secret} ref={ref_secret}")),
            "stored=[REDACTED] ref=[REDACTED]"
        );
        assert_eq!(
            approval_values.redact(partial_secret),
            partial_secret,
            "skipped server's partial secret must never be registered"
        );

        // Dropping the bundle's approval guards stops scrubbing immediately.
        drop(bundle);
        assert_eq!(approval_values.redact(stored_secret), stored_secret);
        assert_eq!(approval_values.redact(ref_secret), ref_secret);

        // Without a ReferenceReader (None), reference-backed servers are skipped with
        // ReferenceUnavailable while stored-value servers still resolve.
        let no_reader = store
            .resolve_for_session(
                &EngineDriver::Codex,
                &settings.get(),
                None,
                &approval_values,
            )
            .await;
        assert_eq!(no_reader.servers.len(), 1);
        assert_eq!(no_reader.servers[0].name, "alpha-stored");
        assert!(
            no_reader
                .skipped
                .iter()
                .any(|s| { s.name == "beta-ref" && s.reason == SkipReason::ReferenceUnavailable })
        );
        drop(no_reader);
        assert_eq!(approval_values.redact(stored_secret), stored_secret);
    }

    #[tokio::test]
    async fn approval_registration_predicate_prevents_short_or_common_env_poisoning() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        let api_token = "sk-real-secret-9999";
        let auth_header = "Bearer linear-live-token-8888";
        let ref_env_val = "op-ref-non-secret-key-7777";

        store
            .upsert(
                &settings,
                "stdio-mixed",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([
                        ("DEBUG".into(), McpSecretInput::Value { value: "1".into() }),
                        (
                            "NO_COLOR".into(),
                            McpSecretInput::Value { value: "1".into() },
                        ),
                        (
                            "NODE_ENV".into(),
                            McpSecretInput::Value {
                                value: "production".into(),
                            },
                        ),
                        (
                            "TZ".into(),
                            McpSecretInput::Value {
                                value: "Asia/Seoul".into(),
                            },
                        ),
                        (
                            "LOG_LEVEL".into(),
                            McpSecretInput::Value {
                                value: "debug".into(),
                            },
                        ),
                        // Secret-named env with too-short value (< 8 chars) must not poison prompts.
                        (
                            "SHORT_TOKEN".into(),
                            McpSecretInput::Value {
                                value: "abc1234".into(),
                            },
                        ),
                        // Secret-named env >= 8 chars MUST be registered.
                        (
                            "API_TOKEN".into(),
                            McpSecretInput::Value {
                                value: api_token.into(),
                            },
                        ),
                        // Non-secret-named env backed by P3-V SecretReference >= 8 chars MUST be registered.
                        (
                            "CUSTOM_SETTING".into(),
                            McpSecretInput::Reference {
                                reference: SecretReference {
                                    provider: "1password".into(),
                                    reference: "op://Vault/Custom/setting".into(),
                                },
                            },
                        ),
                    ]),
                },
            )
            .unwrap();

        store
            .upsert(
                &settings,
                "http-auth",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([
                        (
                            "Authorization".into(),
                            McpSecretInput::Value {
                                value: auth_header.into(),
                            },
                        ),
                        (
                            "X-Short".into(),
                            McpSecretInput::Value {
                                value: "short".into(),
                            },
                        ),
                    ]),
                },
            )
            .unwrap();

        let reader = MockReferenceReader {
            answers: BTreeMap::from([(
                ("1password".into(), "op://Vault/Custom/setting".into()),
                Ok(ref_env_val.into()),
            )]),
        };
        let approval_values = Arc::new(ApprovalValues::default());

        let bundle = store
            .resolve_for_session(
                &EngineDriver::Codex,
                &settings.get(),
                Some(&reader),
                &approval_values,
            )
            .await;

        assert_eq!(bundle.servers.len(), 2);
        assert!(bundle.skipped.is_empty());

        // Common / non-secret / short env values NEVER alter approval prompts.
        let benign_prompt =
            "Run step 1 in production (Asia/Seoul) with debug mode, short flag, and abc1234";
        assert_eq!(approval_values.redact(benign_prompt), benign_prompt);

        // Real API key, HTTP auth header, and reference-backed value ARE scrubbed cleanly.
        assert_eq!(
            approval_values.redact(&format!(
                "tok={api_token} hdr={auth_header} ref={ref_env_val}"
            )),
            "tok=[REDACTED] hdr=[REDACTED] ref=[REDACTED]"
        );

        drop(bundle);
        assert_eq!(approval_values.redact(api_token), api_token);
        assert_eq!(approval_values.redact(auth_header), auth_header);
        assert_eq!(approval_values.redact(ref_env_val), ref_env_val);
    }

    struct HangingReferenceReader;

    #[async_trait::async_trait]
    impl ReferenceReader for HangingReferenceReader {
        async fn read(
            &self,
            _reference: &SecretReference,
        ) -> Result<crate::secrets::SecretValue, ()> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn hanging_reference_reader_times_out_without_blocking_sibling_servers() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        store
            .upsert(
                &settings,
                "alpha-hanging",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.slow.example/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Slow/token".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();
        store
            .upsert(
                &settings,
                "beta-healthy",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "healthy".into()],
                    env: BTreeMap::from([(
                        "API_KEY".into(),
                        McpSecretInput::Value {
                            value: "sk-healthy-sibling-9999".into(),
                        },
                    )]),
                },
            )
            .unwrap();

        let approval_values = Arc::new(ApprovalValues::default());
        let started = std::time::Instant::now();
        let bundle = store
            .resolve_for_driver_kind_with_timeout(
                "codex",
                &settings.get(),
                Some(&HangingReferenceReader),
                &approval_values,
                Duration::from_millis(50),
                &BTreeSet::new(),
            )
            .await;

        assert!(
            started.elapsed() < Duration::from_secs(2),
            "hanging reference reader must time out promptly"
        );
        assert_eq!(bundle.servers.len(), 1);
        assert_eq!(bundle.servers[0].name, "beta-healthy");
        assert_eq!(bundle.skipped.len(), 1);
        assert_eq!(bundle.skipped[0].name, "alpha-hanging");
        assert_eq!(bundle.skipped[0].reason, SkipReason::ReferenceUnavailable);
    }

    #[tokio::test]
    async fn rejects_missing_has_value_blank_reference_and_control_bytes_in_args_env_headers() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        // 1. Blank/whitespace-only reference return -> ReferenceUnavailable
        store
            .upsert(
                &settings,
                "blank-ref",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.example.com/sse".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Blank/token".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();

        // 2. NUL byte in stdio args -> InvalidConfig
        store
            .upsert(
                &settings,
                "nul-arg",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["ok".into(), "bad\0arg".into()],
                    env: BTreeMap::new(),
                },
            )
            .unwrap();

        // 3. NUL byte in resolved env value -> InvalidConfig
        store
            .upsert(
                &settings,
                "nul-env",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::from([(
                        "API_KEY".into(),
                        McpSecretInput::Value {
                            value: "sk-bad\0value-12345".into(),
                        },
                    )]),
                },
            )
            .unwrap();

        // 4. CRLF / NUL in resolved HTTP header values -> InvalidConfig
        for (srv, val) in [
            ("cr-header", "Bearer token\rInjected: 1"),
            ("lf-header", "Bearer token\nInjected: 1"),
            ("nul-header", "Bearer token\0tail"),
        ] {
            store
                .upsert(
                    &settings,
                    srv,
                    McpServerInput::Http {
                        enabled: true,
                        url: "https://mcp.example.com/sse".into(),
                        headers: BTreeMap::from([(
                            "Authorization".into(),
                            McpSecretInput::Value { value: val.into() },
                        )]),
                    },
                )
                .unwrap();
        }

        // 5. Hand-edited slot with has_value: false -> MissingSecret (even if a stale file exists)
        let mut host_settings = settings.get();
        host_settings.mcp_servers.insert(
            "false-slot".into(),
            McpServerConfig::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec![],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretSlot {
                        has_value: false,
                        source: McpSecretSource::Stored,
                        reference_provider: None,
                    },
                )]),
            },
        );

        let reader = MockReferenceReader {
            answers: BTreeMap::from([(
                ("1password".into(), "op://Vault/Blank/token".into()),
                Ok("   \t ".into()),
            )]),
        };
        let approval_values = Arc::new(ApprovalValues::default());
        let bundle = store
            .resolve_for_session(
                &EngineDriver::Codex,
                &host_settings,
                Some(&reader),
                &approval_values,
            )
            .await;

        assert!(bundle.servers.is_empty());
        let skipped: BTreeMap<&str, SkipReason> = bundle
            .skipped
            .iter()
            .map(|s| (s.name.as_str(), s.reason))
            .collect();
        assert_eq!(skipped["blank-ref"], SkipReason::ReferenceUnavailable);
        assert_eq!(skipped["nul-arg"], SkipReason::InvalidConfig);
        assert_eq!(skipped["nul-env"], SkipReason::InvalidConfig);
        assert_eq!(skipped["cr-header"], SkipReason::InvalidConfig);
        assert_eq!(skipped["lf-header"], SkipReason::InvalidConfig);
        assert_eq!(skipped["nul-header"], SkipReason::InvalidConfig);
        assert_eq!(skipped["false-slot"], SkipReason::MissingSecret);
    }

    #[test]
    fn supported_transports_matrix_matches_every_driver_and_rejects_unknown() {
        const STDIO_AND_HTTP: &[McpTransportKind] =
            &[McpTransportKind::Stdio, McpTransportKind::Http];
        const STDIO_ONLY: &[McpTransportKind] = &[McpTransportKind::Stdio];
        const NONE: &[McpTransportKind] = &[];

        for driver in [
            EngineDriver::Codex,
            EngineDriver::ClaudeAgent,
            EngineDriver::Cursor,
            EngineDriver::Opencode,
            EngineDriver::Muse,
            EngineDriver::Pi,
            EngineDriver::Omo,
        ] {
            assert_eq!(
                supported_transports_for_driver(&driver),
                STDIO_AND_HTTP,
                "{driver:?}"
            );
            assert_eq!(
                supported_transports_for_driver_kind(driver.driver_kind()),
                STDIO_AND_HTTP,
                "{driver:?}"
            );
        }

        for driver in [
            EngineDriver::Grok,
            EngineDriver::Antigravity,
            EngineDriver::AcpRegistry {
                agent_id: "kimi".into(),
            },
            EngineDriver::Fx,
        ] {
            assert_eq!(
                supported_transports_for_driver(&driver),
                STDIO_ONLY,
                "{driver:?}"
            );
            assert_eq!(
                supported_transports_for_driver_kind(driver.driver_kind()),
                STDIO_ONLY,
                "{driver:?}"
            );
        }

        for unknown in ["", "futureDriver", "Opencode", "PI", "OMO", "Muse"] {
            assert_eq!(
                supported_transports_for_driver_kind(unknown),
                NONE,
                "unknown driver kind {unknown:?} must not support any transport"
            );
        }
    }

    #[tokio::test]
    async fn sdk_drivers_propagate_stdio_and_http_external_mcp_servers_with_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open(tmp.path());
        let store = McpServerStore::open(tmp.path()).unwrap();

        let stdio_secret = "sk-sdk-stdio-secret-11111";
        let http_secret = "Bearer sdk-http-secret-22222";

        store
            .upsert(
                &settings,
                "local-fs",
                McpServerInput::Stdio {
                    enabled: true,
                    command: "npx".into(),
                    args: vec!["-y".into(), "@mcp/fs".into()],
                    env: BTreeMap::from([(
                        "API_TOKEN".into(),
                        McpSecretInput::Value {
                            value: stdio_secret.into(),
                        },
                    )]),
                },
            )
            .unwrap();
        store
            .upsert(
                &settings,
                "remote-issues",
                McpServerInput::Http {
                    enabled: true,
                    url: "https://mcp.issues.example/mcp".into(),
                    headers: BTreeMap::from([(
                        "Authorization".into(),
                        McpSecretInput::Reference {
                            reference: SecretReference {
                                provider: "1password".into(),
                                reference: "op://Vault/Issues/token".into(),
                            },
                        },
                    )]),
                },
            )
            .unwrap();
        store
            .upsert(
                &settings,
                "disabled-srv",
                McpServerInput::Stdio {
                    enabled: false,
                    command: "npx".into(),
                    args: vec![],
                    env: BTreeMap::new(),
                },
            )
            .unwrap();

        let reader = MockReferenceReader {
            answers: BTreeMap::from([(
                ("1password".into(), "op://Vault/Issues/token".into()),
                Ok(http_secret.into()),
            )]),
        };
        let host_settings = settings.get();
        let approval_values = Arc::new(ApprovalValues::default());

        for driver in [
            EngineDriver::Opencode,
            EngineDriver::Muse,
            EngineDriver::Pi,
            EngineDriver::Omo,
        ] {
            let bundle = store
                .resolve_for_session(&driver, &host_settings, Some(&reader), &approval_values)
                .await;
            assert_eq!(bundle.servers.len(), 2, "{driver:?}");
            assert_eq!(
                bundle.servers[0],
                ResolvedExternalMcpServer {
                    name: "local-fs".into(),
                    provider_name: "local-fs_goat".into(),
                    transport: ExternalMcpTransport::Stdio {
                        command: "npx".into(),
                        args: vec!["-y".into(), "@mcp/fs".into()],
                        env: BTreeMap::from([("API_TOKEN".into(), stdio_secret.into())]),
                    },
                },
                "{driver:?}"
            );
            assert_eq!(
                bundle.servers[1],
                ResolvedExternalMcpServer {
                    name: "remote-issues".into(),
                    provider_name: "remote-issues_goat".into(),
                    transport: ExternalMcpTransport::Http {
                        url: "https://mcp.issues.example/mcp".into(),
                        headers: BTreeMap::from([("Authorization".into(), http_secret.into())]),
                    },
                },
                "{driver:?}"
            );
            assert_eq!(bundle.skipped.len(), 1, "{driver:?}");
            assert_eq!(bundle.skipped[0].name, "disabled-srv", "{driver:?}");
            assert_eq!(bundle.skipped[0].reason, SkipReason::Disabled, "{driver:?}");
            assert_eq!(
                approval_values.redact(&format!("s={stdio_secret} h={http_secret}")),
                "s=[REDACTED] h=[REDACTED]",
                "{driver:?}"
            );
            drop(bundle);
            assert_eq!(approval_values.redact(stdio_secret), stdio_secret);
            assert_eq!(approval_values.redact(http_secret), http_secret);
        }
    }
}
