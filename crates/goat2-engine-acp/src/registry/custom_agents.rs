//! Hardened custom ACP/CLI agent registry with desktop-only write gating, non-desktop env
//! secret stripping, and a serialized mutation queue.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use super::contracts::check_agent_id;
use super::settings::{RegistrySettings, Source};

/// Maximum custom ACP/CLI agents held in one registry.
pub const MAX_CUSTOM_AGENTS: usize = 128;
/// Maximum environment variables per custom agent.
pub const MAX_CUSTOM_AGENT_ENV_VARS: usize = 32;
/// Maximum command arguments per custom agent.
pub const MAX_CUSTOM_AGENT_ARGS: usize = 64;
const MAX_NAME_CHARS: usize = 128;
const MAX_COMMAND_CHARS: usize = 2_048;
const MAX_DESCRIPTION_CHARS: usize = 1_024;
const MAX_ENV_KEY_CHARS: usize = 128;
const MAX_ENV_VALUE_CHARS: usize = 8_192;

/// Reserved or loader-injection environment variables refused on custom agent definitions.
const RESERVED_ENV_KEYS: &[&str] = &[
    "PATH",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "DYLD_FRAMEWORK_PATH",
    "NODE_OPTIONS",
    "PYTHONPATH",
    "RUBYOPT",
    "PERL5OPT",
    "BASH_ENV",
    "ENV",
];

/// Caller surface invoking a custom ACP/CLI registry read or write.
///
/// Only [`RegistryCallerSurface::Desktop`] may mutate custom agent definitions or receive raw
/// environment variable values; every other surface is fail-closed for writes and receives
/// secret-stripped replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistryCallerSurface {
    Desktop,
    Web,
    Mobile,
    RemotePeer,
    Unknown,
}

impl RegistryCallerSurface {
    pub fn is_desktop(self) -> bool {
        matches!(self, Self::Desktop)
    }
}

/// Transport kind of a user-registered custom agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomAgentKind {
    #[default]
    Acp,
    Cli,
}

/// Stored custom ACP/CLI agent definition (may hold secret env values).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: CustomAgentKind,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_enabled() -> bool {
    true
}

impl fmt::Debug for CustomAgentEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env_keys: Vec<&String> = self.env.keys().collect();
        f.debug_struct("CustomAgentEntry")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("command", &self.command)
            .field("args_len", &self.args.len())
            .field("cwd", &self.cwd)
            .field("env_keys", &env_keys)
            .field("enabled", &self.enabled)
            .finish()
    }
}

impl CustomAgentEntry {
    /// Convert this custom agent into [RegistrySettings] (`Source::Local`) for catalog launch.
    pub fn to_registry_settings(&self) -> RegistrySettings {
        RegistrySettings {
            source: Source::Local,
            enabled: self.enabled,
            agent_id: self.id.clone(),
            command_path: self.command.clone(),
            command_args: self.args.clone(),
            ..RegistrySettings::default()
        }
    }

    fn normalize_and_validate(mut self) -> Result<Self, CustomAgentRegistryError> {
        check_agent_id(&mut self.id).map_err(|e| CustomAgentRegistryError::Invalid(e.message))?;
        self.name = self.name.trim().to_owned();
        if self.name.is_empty()
            || self.name.chars().count() > MAX_NAME_CHARS
            || has_control_chars(&self.name)
        {
            return Err(CustomAgentRegistryError::Invalid(
                "Custom agent name must be a non-empty single-line string.".into(),
            ));
        }
        self.command = self.command.trim().to_owned();
        if self.command.is_empty()
            || self.command.chars().count() > MAX_COMMAND_CHARS
            || has_control_chars(&self.command)
        {
            return Err(CustomAgentRegistryError::Invalid(
                "Custom agent command must be a non-empty executable path without control characters."
                    .into(),
            ));
        }
        if self.args.len() > MAX_CUSTOM_AGENT_ARGS {
            return Err(CustomAgentRegistryError::Invalid(format!(
                "Custom agent exceeds maximum argument count ({MAX_CUSTOM_AGENT_ARGS})."
            )));
        }
        if self.args.iter().any(|arg| arg.contains('\0')) {
            return Err(CustomAgentRegistryError::Invalid(
                "Custom agent arguments cannot contain NUL bytes.".into(),
            ));
        }
        if let Some(cwd) = self.cwd.as_mut() {
            *cwd = cwd.trim().to_owned();
            if cwd.is_empty() {
                self.cwd = None;
            } else if has_control_chars(cwd) {
                return Err(CustomAgentRegistryError::Invalid(
                    "Custom agent working directory cannot contain control characters.".into(),
                ));
            }
        }
        if let Some(desc) = self.description.as_mut() {
            *desc = desc.trim().to_owned();
            if desc.is_empty() {
                self.description = None;
            } else if desc.chars().count() > MAX_DESCRIPTION_CHARS {
                return Err(CustomAgentRegistryError::Invalid(format!(
                    "Custom agent description exceeds {MAX_DESCRIPTION_CHARS} characters."
                )));
            }
        }
        if self.env.len() > MAX_CUSTOM_AGENT_ENV_VARS {
            return Err(CustomAgentRegistryError::Invalid(format!(
                "Custom agent exceeds maximum environment variable count ({MAX_CUSTOM_AGENT_ENV_VARS})."
            )));
        }
        let mut clean_env = BTreeMap::new();
        for (raw_key, value) in self.env {
            let key = raw_key.trim().to_owned();
            validate_env_key(&key)?;
            if value.len() > MAX_ENV_VALUE_CHARS || value.contains('\0') {
                return Err(CustomAgentRegistryError::Invalid(format!(
                    "Environment variable '{key}' value is invalid or exceeds maximum length."
                )));
            }
            clean_env.insert(key, value);
        }
        self.env = clean_env;
        Ok(self)
    }
}

/// Wire/API reply for a custom ACP/CLI agent.
///
/// For non-desktop callers, `env` is stripped (`None`) and any stored env secret values are
/// scrubbed from descriptive fields; only sorted `env_keys` metadata is returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentReply {
    pub id: String,
    pub name: String,
    pub kind: CustomAgentKind,
    pub command: String,
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub env_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl CustomAgentReply {
    /// Project a stored [CustomAgentEntry] for `surface`, stripping env secrets on non-desktop
    /// replies.
    pub fn from_entry(entry: &CustomAgentEntry, surface: RegistryCallerSurface) -> Self {
        let env_keys: Vec<String> = entry.env.keys().cloned().collect();
        if surface.is_desktop() {
            return Self {
                id: entry.id.clone(),
                name: entry.name.clone(),
                kind: entry.kind,
                command: entry.command.clone(),
                args: entry.args.clone(),
                cwd: entry.cwd.clone(),
                env_keys,
                env: Some(entry.env.clone()),
                enabled: entry.enabled,
                description: entry.description.clone(),
            };
        }
        let secrets: Vec<&str> = entry
            .env
            .values()
            .map(String::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect();
        Self {
            id: entry.id.clone(),
            name: scrub_for_non_desktop(&entry.name, &secrets),
            kind: entry.kind,
            command: scrub_for_non_desktop(&entry.command, &secrets),
            args: entry
                .args
                .iter()
                .map(|arg| scrub_for_non_desktop(arg, &secrets))
                .collect(),
            cwd: entry
                .cwd
                .as_deref()
                .map(|c| scrub_for_non_desktop(c, &secrets)),
            env_keys,
            env: None,
            enabled: entry.enabled,
            description: entry
                .description
                .as_deref()
                .map(|d| scrub_for_non_desktop(d, &secrets)),
        }
    }

    /// Enforce secret stripping on an already-constructed reply for `surface`.
    pub fn strip_secrets_for_surface(mut self, surface: RegistryCallerSurface) -> Self {
        if !surface.is_desktop() {
            let secrets: Vec<String> = self
                .env
                .take()
                .into_iter()
                .flat_map(|map| map.into_values())
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .collect();
            let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
            self.name = scrub_for_non_desktop(&self.name, &refs);
            self.command = scrub_for_non_desktop(&self.command, &refs);
            self.args = self
                .args
                .iter()
                .map(|arg| scrub_for_non_desktop(arg, &refs))
                .collect();
            self.cwd = self.cwd.as_deref().map(|c| scrub_for_non_desktop(c, &refs));
            self.description = self
                .description
                .as_deref()
                .map(|d| scrub_for_non_desktop(d, &refs));
        }
        self
    }
}

/// Errors returned by [CustomAgentRegistry].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomAgentRegistryError {
    /// Non-desktop caller attempted a registry mutation.
    DesktopOnlyWrite { surface: RegistryCallerSurface },
    /// Input failed validation.
    Invalid(String),
    /// Registry reached [MAX_CUSTOM_AGENTS].
    CapacityExceeded,
    /// Target agent id was not found.
    NotFound(String),
    /// Persistence failed.
    Storage(String),
}

impl fmt::Display for CustomAgentRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DesktopOnlyWrite { surface } => write!(
                f,
                "Custom ACP/CLI agent registry mutations are allowed only from the desktop app (refused {surface:?})."
            ),
            Self::Invalid(msg) => f.write_str(msg),
            Self::CapacityExceeded => write!(
                f,
                "Custom ACP/CLI agent registry is full (max {MAX_CUSTOM_AGENTS})."
            ),
            Self::NotFound(id) => write!(f, "Custom agent '{id}' was not found."),
            Self::Storage(msg) => write!(f, "Custom agent registry storage error: {msg}"),
        }
    }
}

impl std::error::Error for CustomAgentRegistryError {}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct PersistedCustomAgents {
    version: u32,
    agents: BTreeMap<String, CustomAgentEntry>,
}

struct SharedPathStore {
    state: Arc<Mutex<BTreeMap<String, CustomAgentEntry>>>,
    mutation_queue: Arc<AsyncMutex<()>>,
}

static PATH_STORES: LazyLock<Mutex<HashMap<PathBuf, Weak<SharedPathStore>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn canonical_storage_key(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    // Resolve existing symlink ancestors BEFORE applying `..` so `/a/link/../file` resolves
    // through the real target of `link` rather than lexically collapsing to `/a/file`.
    let mut resolved = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if let Ok(canon) = resolved.canonicalize() {
                    resolved = canon;
                }
                resolved.pop();
            }
            other => {
                resolved.push(other.as_os_str());
                if let Ok(canon) = resolved.canonicalize() {
                    resolved = canon;
                }
            }
        }
    }
    resolved
}

fn load_entries_from_disk(
    storage_path: &Path,
) -> Result<BTreeMap<String, CustomAgentEntry>, CustomAgentRegistryError> {
    if !storage_path.exists() {
        return Ok(BTreeMap::new());
    }
    let bytes = std::fs::read(storage_path)
        .map_err(|e| CustomAgentRegistryError::Storage(e.to_string()))?;
    let persisted: PersistedCustomAgents = serde_json::from_slice(&bytes)
        .map_err(|e| CustomAgentRegistryError::Storage(e.to_string()))?;
    let mut validated = BTreeMap::new();
    for (id, entry) in persisted.agents {
        let checked = entry.normalize_and_validate()?;
        if checked.id == id {
            validated.insert(id, checked);
        }
    }
    Ok(validated)
}

fn shared_path_store(
    path: &Path,
) -> Result<(PathBuf, Arc<SharedPathStore>), CustomAgentRegistryError> {
    let key = canonical_storage_key(path);
    let mut map = PATH_STORES.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return Ok((key, existing));
    }
    let agents = load_entries_from_disk(&key)?;
    let store = Arc::new(SharedPathStore {
        state: Arc::new(Mutex::new(agents)),
        mutation_queue: Arc::new(AsyncMutex::new(())),
    });
    map.insert(key.clone(), Arc::downgrade(&store));
    Ok((key, store))
}

/// Thread-safe custom ACP/CLI agent registry with desktop-only writes, non-desktop secret
/// stripping, and a serialized async mutation queue.
#[derive(Clone, Default)]
pub struct CustomAgentRegistry {
    state: Arc<Mutex<BTreeMap<String, CustomAgentEntry>>>,
    mutation_queue: Arc<AsyncMutex<()>>,
    storage_path: Option<PathBuf>,
    /// Keeps the per-path shared store entry alive for as long as any handle to that path exists.
    _path_store: Option<Arc<SharedPathStore>>,
}

impl fmt::Debug for CustomAgentRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.state.lock().unwrap_or_else(|e| e.into_inner()).len();
        f.debug_struct("CustomAgentRegistry")
            .field("count", &count)
            .field("has_storage_path", &self.storage_path.is_some())
            .finish()
    }
}

impl CustomAgentRegistry {
    /// Create an in-memory custom agent registry.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Create or load a disk-backed custom agent registry at `storage_path`. Multiple handles
    /// opened for the same resolved path share both in-memory state and the serialized mutation queue.
    pub fn open(storage_path: PathBuf) -> Result<Self, CustomAgentRegistryError> {
        let (resolved_path, store) = shared_path_store(&storage_path)?;
        Ok(Self {
            state: Arc::clone(&store.state),
            mutation_queue: Arc::clone(&store.mutation_queue),
            storage_path: Some(resolved_path),
            _path_store: Some(store),
        })
    }

    /// Run an async registry mutation strictly one at a time through the serialized mutation queue.
    /// Rejects non-desktop callers before entering the queue.
    pub async fn with_serialized_mutation<T, F, Fut>(
        &self,
        surface: RegistryCallerSurface,
        mutation: F,
    ) -> Result<T, CustomAgentRegistryError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<T, CustomAgentRegistryError>>,
    {
        require_desktop_write(surface)?;
        let _permit = self.mutation_queue.lock().await;
        mutation().await
    }

    /// Register or replace a custom ACP/CLI agent. Desktop-only and serialized.
    pub async fn upsert(
        &self,
        surface: RegistryCallerSurface,
        entry: CustomAgentEntry,
    ) -> Result<CustomAgentReply, CustomAgentRegistryError> {
        require_desktop_write(surface)?;
        let checked = entry.normalize_and_validate()?;
        let _permit = self.mutation_queue.lock().await;
        let reply = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.contains_key(&checked.id) && state.len() >= MAX_CUSTOM_AGENTS {
                return Err(CustomAgentRegistryError::CapacityExceeded);
            }
            let reply = CustomAgentReply::from_entry(&checked, surface);
            let mut next = state.clone();
            next.insert(checked.id.clone(), checked);
            self.persist_locked(&next)?;
            *state = next;
            reply
        };
        Ok(reply)
    }

    /// Remove a custom agent by id. Desktop-only and serialized.
    pub async fn remove(
        &self,
        surface: RegistryCallerSurface,
        agent_id: &str,
    ) -> Result<bool, CustomAgentRegistryError> {
        require_desktop_write(surface)?;
        let mut id = agent_id.to_owned();
        check_agent_id(&mut id).map_err(|e| CustomAgentRegistryError::Invalid(e.message))?;
        let _permit = self.mutation_queue.lock().await;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.contains_key(&id) {
            return Ok(false);
        }
        let mut next = state.clone();
        next.remove(&id);
        self.persist_locked(&next)?;
        *state = next;
        Ok(true)
    }

    /// Toggle a custom agent's enabled flag. Desktop-only and serialized.
    pub async fn set_enabled(
        &self,
        surface: RegistryCallerSurface,
        agent_id: &str,
        enabled: bool,
    ) -> Result<CustomAgentReply, CustomAgentRegistryError> {
        require_desktop_write(surface)?;
        let mut id = agent_id.to_owned();
        check_agent_id(&mut id).map_err(|e| CustomAgentRegistryError::Invalid(e.message))?;
        let _permit = self.mutation_queue.lock().await;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = state.clone();
        let Some(entry) = next.get_mut(&id) else {
            return Err(CustomAgentRegistryError::NotFound(id));
        };
        entry.enabled = enabled;
        let reply = CustomAgentReply::from_entry(entry, surface);
        self.persist_locked(&next)?;
        *state = next;
        Ok(reply)
    }

    /// List all registered custom agents projected for `surface` (stripping env secrets for
    /// non-desktop callers).
    pub fn list(&self, surface: RegistryCallerSurface) -> Vec<CustomAgentReply> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|entry| CustomAgentReply::from_entry(entry, surface))
            .collect()
    }

    /// Fetch one registered custom agent projected for `surface` (stripping env secrets for
    /// non-desktop callers).
    pub fn get(&self, agent_id: &str, surface: RegistryCallerSurface) -> Option<CustomAgentReply> {
        let id = agent_id.trim();
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|entry| CustomAgentReply::from_entry(entry, surface))
    }

    fn persist_locked(
        &self,
        agents: &BTreeMap<String, CustomAgentEntry>,
    ) -> Result<(), CustomAgentRegistryError> {
        let Some(path) = self.storage_path.as_deref() else {
            return Ok(());
        };
        write_atomic_json(
            path,
            &PersistedCustomAgents {
                version: 1,
                agents: agents.clone(),
            },
        )
    }
}

fn require_desktop_write(surface: RegistryCallerSurface) -> Result<(), CustomAgentRegistryError> {
    if surface.is_desktop() {
        Ok(())
    } else {
        Err(CustomAgentRegistryError::DesktopOnlyWrite { surface })
    }
}

fn has_control_chars(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn validate_env_key(key: &str) -> Result<(), CustomAgentRegistryError> {
    let mut chars = key.chars();
    let valid_ident = !key.is_empty()
        && key.len() <= MAX_ENV_KEY_CHARS
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid_ident {
        return Err(CustomAgentRegistryError::Invalid(format!(
            "Invalid environment variable name '{key}'."
        )));
    }
    let upper = key.to_ascii_uppercase();
    if upper.starts_with("GOAT2_") || RESERVED_ENV_KEYS.contains(&upper.as_str()) {
        return Err(CustomAgentRegistryError::Invalid(format!(
            "Environment variable '{key}' is reserved and cannot be overridden by a custom agent."
        )));
    }
    Ok(())
}

fn scrub_for_non_desktop(text: &str, env_secrets: &[&str]) -> String {
    let mut scrubbed = goat2_secret_redaction::redact_text(text);
    scrubbed = redact_sensitive_cli_flag(&scrubbed);
    for secret in env_secrets {
        if secret.is_empty() {
            continue;
        }
        if secret.len() >= 4 {
            if scrubbed.contains(secret) {
                scrubbed = scrubbed.replace(secret, "[redacted]");
            }
        } else {
            scrubbed = replace_bounded_secret(&scrubbed, secret);
        }
    }
    scrubbed
}

fn redact_sensitive_cli_flag(text: &str) -> String {
    const SENSITIVE_FLAGS: &[&str] = &[
        "--token=",
        "--api-key=",
        "--apikey=",
        "--secret=",
        "--password=",
        "--auth=",
    ];
    let lower = text.to_ascii_lowercase();
    for flag in SENSITIVE_FLAGS {
        if lower.starts_with(flag) {
            return format!("{}{}", &text[..flag.len()], "[redacted]");
        }
    }
    text.to_owned()
}

fn replace_bounded_secret(text: &str, secret: &str) -> String {
    if text == secret {
        return "[redacted]".to_owned();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find(secret) {
        let start = cursor + rel;
        let end = start + secret.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        out.push_str(&text[cursor..start]);
        if left_ok && right_ok {
            out.push_str("[redacted]");
        } else {
            out.push_str(secret);
        }
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn write_atomic_json<T: Serialize>(path: &Path, value: &T) -> Result<(), CustomAgentRegistryError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| CustomAgentRegistryError::Storage(e.to_string()))?;
    }
    let payload = serde_json::to_vec_pretty(value)
        .map_err(|e| CustomAgentRegistryError::Storage(e.to_string()))?;
    let seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("custom-agents.json");
    let tmp = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    write_private_new_file(&tmp, &payload)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(CustomAgentRegistryError::Storage(err.to_string()));
    }
    Ok(())
}

fn write_private_new_file(path: &Path, bytes: &[u8]) -> Result<(), CustomAgentRegistryError> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options
        .open(path)
        .map_err(|e| CustomAgentRegistryError::Storage(e.to_string()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| CustomAgentRegistryError::Storage(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn sample_entry(id: &str) -> CustomAgentEntry {
        CustomAgentEntry {
            id: id.into(),
            name: "Custom CLI".into(),
            kind: CustomAgentKind::Acp,
            command: "/usr/local/bin/my-agent".into(),
            args: vec!["acp".into(), "--token=super-secret-value-99".into()],
            cwd: None,
            env: BTreeMap::from([
                ("API_KEY".into(), "super-secret-value-99".into()),
                ("SHORT_PIN".into(), "x9z".into()),
                ("CUSTOM_ENDPOINT".into(), "https://internal.example".into()),
            ]),
            enabled: true,
            description: Some("Uses super-secret-value-99 and pin=x9z".into()),
        }
    }

    #[tokio::test]
    async fn non_desktop_writes_are_refused_and_replies_strip_env_secrets() {
        let registry = CustomAgentRegistry::in_memory();
        for surface in [
            RegistryCallerSurface::Web,
            RegistryCallerSurface::Mobile,
            RegistryCallerSurface::RemotePeer,
            RegistryCallerSurface::Unknown,
        ] {
            assert_eq!(
                registry.upsert(surface, sample_entry("my-agent")).await,
                Err(CustomAgentRegistryError::DesktopOnlyWrite { surface })
            );
            assert_eq!(
                registry.remove(surface, "my-agent").await,
                Err(CustomAgentRegistryError::DesktopOnlyWrite { surface })
            );
            assert_eq!(
                registry.set_enabled(surface, "my-agent", false).await,
                Err(CustomAgentRegistryError::DesktopOnlyWrite { surface })
            );
        }

        let created = registry
            .upsert(RegistryCallerSurface::Desktop, sample_entry("my-agent"))
            .await
            .expect("desktop write allowed");
        assert_eq!(
            created
                .env
                .as_ref()
                .and_then(|e| e.get("API_KEY"))
                .map(String::as_str),
            Some("super-secret-value-99")
        );

        for surface in [
            RegistryCallerSurface::Web,
            RegistryCallerSurface::Mobile,
            RegistryCallerSurface::RemotePeer,
            RegistryCallerSurface::Unknown,
        ] {
            let reply = registry.get("my-agent", surface).expect("visible metadata");
            assert_eq!(reply.env, None, "non-desktop must strip env map");
            assert_eq!(
                reply.env_keys,
                vec!["API_KEY", "CUSTOM_ENDPOINT", "SHORT_PIN"]
            );
            let wire = serde_json::to_string(&reply).expect("serialize");
            assert!(!wire.contains("super-secret-value-99"), "leaked: {wire}");
            assert!(!wire.contains("pin=x9z"), "short secret leaked: {wire}");
            assert!(!wire.contains("https://internal.example"), "leaked: {wire}");
        }
    }

    #[tokio::test]
    async fn serialized_mutation_queue_runs_writes_one_at_a_time_and_persists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("custom-agents.json");
        let registry = CustomAgentRegistry::open(path.clone()).expect("open");
        let (entered_tx, entered_rx) = oneshot::channel::<()>();
        let (release_tx, release_rx) = oneshot::channel::<()>();

        let reg_first = registry.clone();
        let first = tokio::spawn(async move {
            reg_first
                .with_serialized_mutation(RegistryCallerSurface::Desktop, || async {
                    let _ = entered_tx.send(());
                    let _ = release_rx.await;
                    Ok(())
                })
                .await
        });
        entered_rx.await.expect("entered");

        let reg_second = registry.clone();
        let second = tokio::spawn(async move {
            reg_second
                .upsert(RegistryCallerSurface::Desktop, sample_entry("queued-agent"))
                .await
        });
        tokio::task::yield_now().await;
        assert!(
            registry
                .get("queued-agent", RegistryCallerSurface::Desktop)
                .is_none(),
            "second mutation must wait behind held queue permit"
        );
        release_tx.send(()).expect("release");
        first.await.expect("join").expect("first ok");
        second.await.expect("join").expect("second ok");

        let reloaded = CustomAgentRegistry::open(path.clone()).expect("reopen");
        assert!(
            reloaded
                .get("queued-agent", RegistryCallerSurface::Desktop)
                .is_some()
        );

        // Two handles to a path under a not-yet-existing parent share the same store once created.
        let path2 = dir.path().join("new-dir").join("shared.json");
        let handle_a = CustomAgentRegistry::open(path2.clone()).expect("open a");
        handle_a
            .upsert(RegistryCallerSurface::Desktop, sample_entry("agent-a"))
            .await
            .expect("a upsert");
        let handle_b = CustomAgentRegistry::open(path2.clone()).expect("open b");
        handle_b
            .upsert(RegistryCallerSurface::Desktop, sample_entry("agent-b"))
            .await
            .expect("b upsert");
        handle_a
            .upsert(RegistryCallerSurface::Desktop, sample_entry("agent-c"))
            .await
            .expect("a second upsert must not erase agent-b");
        drop(handle_a);
        drop(handle_b);
        let fresh = CustomAgentRegistry::open(path2).expect("reopen fresh");
        assert!(
            fresh
                .get("agent-a", RegistryCallerSurface::Desktop)
                .is_some()
        );
        assert!(
            fresh
                .get("agent-b", RegistryCallerSurface::Desktop)
                .is_some()
        );
        assert!(
            fresh
                .get("agent-c", RegistryCallerSurface::Desktop)
                .is_some()
        );
    }

    #[tokio::test]
    async fn rejects_reserved_env_keys_and_invalid_entries() {
        let registry = CustomAgentRegistry::in_memory();
        let mut bad = sample_entry("bad-env");
        bad.env.insert("LD_PRELOAD".into(), "/tmp/evil.so".into());
        assert!(matches!(
            registry.upsert(RegistryCallerSurface::Desktop, bad).await,
            Err(CustomAgentRegistryError::Invalid(_))
        ));
    }
}
