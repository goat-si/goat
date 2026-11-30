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

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{
    McpSecretInput, McpSecretSlot, McpSecretSource, McpServerConfig, McpServerInput,
    SECRET_REDACTED, has_control_or_outer_whitespace, is_loopback_hostname, is_valid_env_key,
    is_valid_header_name, url_has_raw_userinfo_at, validate_mcp_server_name,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::secrets::{FileSecretStore, SecretStore, StoreError, redact};
use crate::settings::SettingsStore;

/// Entry keys longer than this switch to SHA-256 hex in the secret filename so
/// `FileSecretStore::temp_path` (`<name>.bin.<uuid>.tmp`) never hits `NAME_MAX` (255).
const LONG_ENTRY_KEY_BYTES: usize = 64;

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

    /// Creates or updates an external MCP server, persisting secret values exclusively in
    /// [FileSecretStore] and redacted metadata in [SettingsStore].
    pub fn upsert(
        &self,
        settings: &SettingsStore,
        name: &str,
        input: McpServerInput,
    ) -> Result<McpServerConfig, McpServerError> {
        validate_server_input(name, &input).map_err(McpServerError::InvalidInput)?;

        let lock = self.secrets.consume_lock();
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        let current_settings = settings.get();
        let existing = current_settings.mcp_servers.get(name);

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
}
