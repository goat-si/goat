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
use std::sync::atomic::{AtomicU64, Ordering};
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
        "codex" | "claudeAgent" | "cursor" | "opencode" | "muse" | "pi" | "omo" | "mhc" => {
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
    format!("{name}{}", goat2_contracts::MCP_PROVIDER_NAME_SUFFIX)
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

fn has_duplicate_http_header_names<'a>(keys: impl Iterator<Item = &'a String>) -> bool {
    let mut seen = BTreeSet::new();
    keys.into_iter()
        .any(|key| !seen.insert(key.to_ascii_lowercase()))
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
            if has_duplicate_http_header_names(headers.keys()) {
                return Err("HTTP header names must be unique (ignoring case).".to_owned());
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
    mutation_epoch: AtomicU64,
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
            mutation_epoch: AtomicU64::new(0),
        })
    }

    pub fn with_secret_store(secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            mutation_epoch: AtomicU64::new(0),
        }
    }

    /// Host-local epoch of successful MCP server configuration writes. Engine sessions capture it
    /// when their server snapshot is resolved; a later write makes that snapshot unsafe to reuse.
    pub fn mutation_epoch(&self) -> u64 {
        self.mutation_epoch.load(Ordering::SeqCst)
    }

    fn note_mutation(&self) {
        self.mutation_epoch.fetch_add(1, Ordering::SeqCst);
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
        // Writers hold this same lock from staging through commit or rollback. Readers wait for
        // that point so a failed write can never publish a staged credential to a session.
        let lock = self.secrets.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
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
                        || has_duplicate_http_header_names(headers.keys())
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
            // The epoch marks a committed configuration. A start that captured the old epoch but
            // read this committed snapshot is rejected at admission; a failed write never bumps it.
            self.note_mutation();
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
                s.mcp_eager_servers.retain(|item| item.as_str() != name);
                s.mcp_lazy_start_servers
                    .retain(|item| item.as_str() != name);
            })
            .map_err(|err| McpServerError::Settings(redact::redact_diagnostic(&err)))?;
        // The epoch marks a committed removal. A start racing the commit keeps the old epoch and
        // is rejected at admission; a failed removal never invalidates sessions.
        self.note_mutation();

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
mod header_names_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod google_name_tests {
    use super::goat_mcp_provider_name;

    /// The names GOAT really gives the servers are the ones the store recognises.
    #[test]
    fn the_store_recognises_the_names_engines_are_given() {
        for id in goat2_contracts::GOOGLE_WORKSPACE_CONNECTOR_IDS {
            let server = goat_mcp_provider_name(id);
            for name in [
                format!("{server}.list"),
                format!("mcp__{server}__list"),
                format!("{server}_list"),
            ] {
                assert_eq!(
                    goat2_contracts::google_connector_of_tool_name(&name),
                    Some(id),
                    "{name}"
                );
            }
        }
    }
}
