//! Codex lifecycle hook discovery (`hooks/list`) and atomic trust/enablement writes
//! (`config/batchWrite` on `hooks.state`).
//!
//! Security invariants (C4):
//! - Raw Codex hook keys (`{source_path}:{event}:{group}:{handler}`) NEVER cross the wire.
//!   Clients receive a host-process-salted opaque `hookId` (`codex_hook_<32 hex chars>`).
//! - Display fields (`sourcePath`, `command`, `statusMessage`, `warnings`, `errors`, `cwd`) pass
//!   through [`Redactor::diagnostic`] so private provider homes and credential-shaped tokens are
//!   scrubbed.
//! - On update, the host re-runs `hooks/list` on the owning instance, maps each `hookId` back to
//!   the live hook metadata, refuses unknown IDs, refuses `isManaged` hooks, refuses stale
//!   `trustedHash != live.current_hash` (TOCTOU conflict), and writes ONE atomic `config/batchWrite`
//!   edit (`keyPath: "hooks.state"`, `mergeStrategy: "upsert"`, `reloadUserConfig: true`) keyed by
//!   the host-verified raw keys.
//! - Config-home hook generations are tracked per canonicalized resolved `config.toml` home so
//!   AuthOverlay instances sharing a symlinked `config.toml` all observe [`ProgramStatus::Stale`]
//!   after a successful (`status == "ok"`) write.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_contracts::{
    CodexHookErrorInfo, CodexHookHandler, CodexHookMetadata, CodexHookSource, CodexHookStateUpdate,
    CodexHookTrustStatus, CodexHooksListEntry, CodexHooksResult, CodexHooksStatus,
    MAX_CODEX_HOOK_HASH_BYTES, MAX_CODEX_HOOK_UPDATE_BYTES, MAX_CODEX_HOOK_UPDATES,
};
use goat2_engine_api::{EngineError, ProviderTarget};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::engine::fence::{self, Purpose};
use crate::engine::{
    CodexEngineOptions, base_launch, instance_layout, instance_options, materialize,
};

const FORCE_KILL_AFTER: Duration = Duration::from_secs(2);
use crate::home_layout::Redactor;
use crate::process::ChildProcess;
use crate::protocol::client::InitializeParams;
use crate::protocol::methods;
use crate::transport::{CallError, Connection};

/// Upper bound for a short-lived Codex `hooks/list` or `config/batchWrite` exchange.
const HOOKS_RPC_TIMEOUT: Duration = Duration::from_secs(20);
const JSON_RPC_METHOD_NOT_FOUND: i64 = -32601;

/// Per-config-home hook config generation registry and process-scoped `hookId` salt.
pub struct HooksGenerations {
    salt: [u8; 32],
    counters: Mutex<HashMap<PathBuf, Arc<AtomicU64>>>,
    /// Latest generation per config home for sessions that wait on a change (a session with an
    /// open hook approval notice re-lists when a trust write lands, engine/hook_trust.rs).
    changes: Mutex<HashMap<PathBuf, tokio::sync::watch::Sender<u64>>>,
}

impl Default for HooksGenerations {
    fn default() -> Self {
        Self::new()
    }
}

impl HooksGenerations {
    pub fn new() -> Self {
        Self {
            salt: generate_process_salt(),
            counters: Mutex::new(HashMap::new()),
            changes: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_salt(salt: [u8; 32]) -> Self {
        Self {
            salt,
            counters: Mutex::new(HashMap::new()),
            changes: Mutex::new(HashMap::new()),
        }
    }

    /// Computes a deterministic, host-process-salted opaque `hookId` for a raw Codex hook key.
    pub fn hook_id(&self, raw_key: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.salt);
        hasher.update([0u8]);
        hasher.update(raw_key.as_bytes());
        let digest = hasher.finalize();
        let mut out = String::with_capacity("codex_hook_".len() + 32);
        out.push_str("codex_hook_");
        for byte in &digest[..16] {
            use std::fmt::Write;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    /// Returns the shared atomic generation counter for a canonicalized config-home directory.
    pub fn counter(&self, config_home: &Path) -> Arc<AtomicU64> {
        let key = canonical_or_owned(config_home);
        let mut map = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(
            map.entry(key)
                .or_insert_with(|| Arc::new(AtomicU64::new(0))),
        )
    }

    /// Reads the current hook config generation for `config_home`.
    pub fn current(&self, config_home: &Path) -> u64 {
        self.counter(config_home).load(Ordering::Acquire)
    }

    /// Advances the hook config generation for `config_home` and returns the new value.
    pub fn bump(&self, config_home: &Path) -> u64 {
        let next = self.counter(config_home).fetch_add(1, Ordering::AcqRel) + 1;
        let key = canonical_or_owned(config_home);
        let changes = self.changes.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(sender) = changes.get(&key) {
            sender.send_replace(next);
        }
        next
    }

    /// A receiver that observes every later [Self::bump] of `config_home` (latest value only, so
    /// a session that was busy never misses that a write happened).
    pub fn subscribe(&self, config_home: &Path) -> tokio::sync::watch::Receiver<u64> {
        let key = canonical_or_owned(config_home);
        let current = self.current(config_home);
        let mut changes = self.changes.lock().unwrap_or_else(|p| p.into_inner());
        changes
            .entry(key)
            .or_insert_with(|| tokio::sync::watch::channel(current).0)
            .subscribe()
    }
}

fn generate_process_salt() -> [u8; 32] {
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    // Mix four independent OS-seeded RandomState hashers (no extra RNG crate required).
    for i in 0u64..4 {
        let state = std::collections::hash_map::RandomState::new();
        let mut h = state.build_hasher();
        h.write_u64(i);
        hasher.update(h.finish().to_le_bytes());
    }
    hasher.finalize().into()
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Resolves the canonical config-home directory whose `config.toml` holds `hooks.state`.
///
/// For `HomeLayout::AuthOverlay`, `config.toml` is a symlink into `shared`, so both default and
/// overlay instances resolve to the same `shared` directory.
pub fn resolved_config_home(
    options: &CodexEngineOptions,
    target: Option<&ProviderTarget>,
) -> PathBuf {
    let raw = match instance_layout(options, target) {
        Some(layout) => layout.shared().to_path_buf(),
        None => config_home(options),
    };
    canonical_or_owned(&raw)
}

/// The home a Codex process with `options` uses when GOAT names none, as its variables spell it.
pub(crate) fn config_home(options: &CodexEngineOptions) -> PathBuf {
    let env = |name: &str| {
        options
            .env_set
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| PathBuf::from(v))
            .or_else(|| std::env::var_os(name).map(PathBuf::from))
            .filter(|p| !p.as_os_str().is_empty())
    };
    config_home_from_env(cfg!(windows), env)
}

fn config_home_from_env(windows: bool, env: impl Fn(&str) -> Option<PathBuf>) -> PathBuf {
    env("CODEX_HOME").unwrap_or_else(|| {
        let (first, second) = if windows {
            ("USERPROFILE", "HOME")
        } else {
            ("HOME", "USERPROFILE")
        };
        env(first)
            .or_else(|| env(second))
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".codex")
    })
}

/// True only if the instance's launch arguments explicitly opt into `--dangerously-bypass-hook-trust`
/// or `-c bypass_hook_trust=true`. GOAT itself never sets this flag in any `RuntimeMode`.
pub fn launch_bypasses_hook_trust(options: &CodexEngineOptions) -> bool {
    let mut iter = options.extra_args.iter();
    while let Some(raw) = iter.next() {
        let arg = raw.to_string_lossy();
        if arg == "--dangerously-bypass-hook-trust" {
            return true;
        }
        if arg == "-c" || arg == "--config" {
            if let Some(next) = iter.next() {
                let val = next.to_string_lossy();
                if val.trim() == "bypass_hook_trust=true" {
                    return true;
                }
            }
        } else if let Some(rest) = arg
            .strip_prefix("--config=")
            .or_else(|| arg.strip_prefix("-c"))
            && rest.trim() == "bypass_hook_trust=true"
        {
            return true;
        }
    }
    false
}

/// Validates a batch of hook state updates before opening a Codex app-server process.
pub fn validate_updates(updates: &[CodexHookStateUpdate]) -> Result<(), EngineError> {
    if updates.is_empty() {
        return Err(EngineError::NotAllowed(
            "At least one hook update is required.".into(),
        ));
    }
    if updates.len() > MAX_CODEX_HOOK_UPDATES {
        return Err(EngineError::NotAllowed(format!(
            "At most {MAX_CODEX_HOOK_UPDATES} hook updates may be sent in one batch."
        )));
    }
    let serialized_len = serde_json::to_vec(updates)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if serialized_len > MAX_CODEX_HOOK_UPDATE_BYTES {
        return Err(EngineError::NotAllowed(
            "Hook update batch exceeds the maximum payload size.".into(),
        ));
    }
    let mut seen = HashSet::with_capacity(updates.len());
    for update in updates {
        if !is_valid_hook_id(&update.hook_id) {
            return Err(EngineError::NotAllowed("Invalid hook identifier.".into()));
        }
        if !seen.insert(update.hook_id.as_str()) {
            return Err(EngineError::NotAllowed(
                "Duplicate hook identifier in update batch.".into(),
            ));
        }
        if update.trusted_hash.is_none() && update.enabled.is_none() {
            return Err(EngineError::NotAllowed(
                "Each hook update must set trustedHash or enabled.".into(),
            ));
        }
        if let Some(hash) = update.trusted_hash.as_deref()
            && !is_valid_hook_hash(hash)
        {
            return Err(EngineError::NotAllowed("Invalid hook hash format.".into()));
        }
    }
    Ok(())
}

fn is_valid_hook_id(id: &str) -> bool {
    let Some(hex) = id.strip_prefix("codex_hook_") else {
        return false;
    };
    hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_hook_hash(hash: &str) -> bool {
    !hash.is_empty()
        && hash.len() <= MAX_CODEX_HOOK_HASH_BYTES
        && hash
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHooksListResponse {
    #[serde(default)]
    data: Vec<RawHooksListEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHooksListEntry {
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    hooks: Vec<RawHookMetadata>,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    errors: Vec<RawHookErrorInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHookErrorInfo {
    #[serde(default)]
    path: String,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "handlerType", rename_all = "camelCase")]
enum RawHookHandler {
    Command {
        command: String,
        #[serde(default)]
        r#async: bool,
    },
    McpTool {
        server: String,
        tool: String,
    },
    Prompt {},
    Agent {},
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHookMetadata {
    key: String,
    event_name: String,
    #[serde(flatten)]
    handler: RawHookHandler,
    #[serde(default)]
    matcher: Option<String>,
    #[serde(default)]
    timeout_sec: u64,
    #[serde(default)]
    status_message: Option<String>,
    #[serde(default)]
    additional_context_limit: Option<u64>,
    #[serde(default)]
    source_path: String,
    #[serde(default = "default_source")]
    source: CodexHookSource,
    #[serde(default)]
    plugin_id: Option<String>,
    #[serde(default)]
    environment_id: Option<String>,
    #[serde(default)]
    display_order: i64,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    is_managed: bool,
    #[serde(default)]
    current_hash: String,
    trust_status: CodexHookTrustStatus,
}

fn default_source() -> CodexHookSource {
    CodexHookSource::Unknown
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawConfigWriteResponse {
    status: String,
}

fn project_entries(
    raw: &[RawHooksListEntry],
    gens: &HooksGenerations,
    redactor: &Redactor,
) -> Vec<CodexHooksListEntry> {
    raw.iter()
        .map(|entry| CodexHooksListEntry {
            cwd: redactor.diagnostic(&entry.cwd),
            hooks: entry
                .hooks
                .iter()
                .map(|hook| {
                    let handler = match &hook.handler {
                        RawHookHandler::Command { command, r#async } => CodexHookHandler::Command {
                            command: redactor.diagnostic(command),
                            r#async: *r#async,
                        },
                        RawHookHandler::McpTool { server, tool } => CodexHookHandler::McpTool {
                            server: redactor.diagnostic(server),
                            tool: redactor.diagnostic(tool),
                        },
                        RawHookHandler::Prompt {} => CodexHookHandler::Prompt {},
                        RawHookHandler::Agent {} => CodexHookHandler::Agent {},
                    };
                    CodexHookMetadata {
                        hook_id: gens.hook_id(&hook.key),
                        event_name: hook.event_name.clone(),
                        handler,
                        matcher: hook.matcher.as_deref().map(|m| redactor.diagnostic(m)),
                        timeout_sec: u32::try_from(hook.timeout_sec).unwrap_or(u32::MAX),
                        status_message: hook
                            .status_message
                            .as_deref()
                            .map(|m| redactor.diagnostic(m)),
                        additional_context_limit: hook
                            .additional_context_limit
                            .map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
                        source_path: redactor.diagnostic(&hook.source_path),
                        source: hook.source,
                        plugin_id: hook.plugin_id.as_deref().map(|p| redactor.diagnostic(p)),
                        environment_id: hook
                            .environment_id
                            .as_deref()
                            .map(|e| redactor.diagnostic(e)),
                        display_order: i32::try_from(hook.display_order).unwrap_or(i32::MAX),
                        enabled: hook.enabled,
                        is_managed: hook.is_managed,
                        current_hash: hook.current_hash.clone(),
                        trust_status: hook.trust_status,
                    }
                })
                .collect(),
            warnings: entry
                .warnings
                .iter()
                .map(|w| redactor.diagnostic(w))
                .collect(),
            errors: entry
                .errors
                .iter()
                .map(|err| CodexHookErrorInfo {
                    path: redactor.diagnostic(&err.path),
                    message: redactor.diagnostic(&err.message),
                })
                .collect(),
        })
        .collect()
}

fn is_method_not_found(err: &CallError) -> bool {
    matches!(err, CallError::Rpc(rpc) if rpc.code == JSON_RPC_METHOD_NOT_FOUND)
}

/// Lists the hooks of a thread loaded in this app-server (`hooks/list { threadId }`, the set the
/// running session actually runs, its environments included). Codex versions that refuse the
/// thread form are asked for `cwds` instead. Bounded by [HOOKS_RPC_TIMEOUT].
pub(crate) async fn list_thread_hooks_on_conn(
    conn: &Connection,
    thread_id: &str,
    cwds: &[String],
    gens: &HooksGenerations,
    redactor: &Redactor,
) -> Result<CodexHooksResult, EngineError> {
    let exchange = async {
        let raw = match fetch_raw_hooks_with(conn, &json!({ "threadId": thread_id })).await {
            Ok(raw) => raw,
            Err(_) => fetch_raw_hooks_on_conn(conn, cwds).await?,
        };
        Ok(match raw {
            Some(raw) => CodexHooksResult {
                status: CodexHooksStatus::Ok,
                bypass_hook_trust: false,
                entries: project_entries(&raw, gens, redactor),
                message: None,
            },
            None => CodexHooksResult {
                status: CodexHooksStatus::Unsupported,
                bypass_hook_trust: false,
                entries: Vec::new(),
                message: None,
            },
        })
    };
    tokio::time::timeout(HOOKS_RPC_TIMEOUT, exchange)
        .await
        .unwrap_or_else(|_| {
            Err(EngineError::Unavailable(
                "Codex hooks/list timed out.".into(),
            ))
        })
}

fn hooks_list_params(cwds: &[String]) -> Value {
    if cwds.is_empty() {
        json!({})
    } else {
        json!({ "cwds": cwds })
    }
}

async fn fetch_raw_hooks_on_conn(
    conn: &Connection,
    cwds: &[String],
) -> Result<Option<Vec<RawHooksListEntry>>, EngineError> {
    fetch_raw_hooks_with(conn, &hooks_list_params(cwds)).await
}

async fn fetch_raw_hooks_with(
    conn: &Connection,
    params: &Value,
) -> Result<Option<Vec<RawHooksListEntry>>, EngineError> {
    match conn.request_value("hooks/list", params).await {
        Ok(value) => {
            let parsed: RawHooksListResponse = serde_json::from_value(value).map_err(|_| {
                EngineError::Unavailable("Codex returned an invalid hooks/list response.".into())
            })?;
            Ok(Some(parsed.data))
        }
        Err(ref err) if is_method_not_found(err) => Ok(None),
        Err(CallError::Deadline { .. }) => Err(EngineError::Unavailable(
            "Codex hooks/list timed out.".into(),
        )),
        Err(_) => Err(EngineError::Unavailable(
            "Codex hooks/list request failed.".into(),
        )),
    }
}

/// Executes `hooks/list` on an already-initialized Codex app-server [`Connection`].
pub(crate) async fn list_hooks_on_conn(
    conn: &Connection,
    cwds: &[String],
    bypass_hook_trust: bool,
    gens: &HooksGenerations,
    redactor: &Redactor,
) -> Result<CodexHooksResult, EngineError> {
    let Some(raw) = fetch_raw_hooks_on_conn(conn, cwds).await? else {
        return Ok(CodexHooksResult {
            status: CodexHooksStatus::Unsupported,
            bypass_hook_trust,
            entries: Vec::new(),
            message: Some("Installed Codex CLI does not support hooks/list.".into()),
        });
    };
    Ok(CodexHooksResult {
        status: CodexHooksStatus::Ok,
        bypass_hook_trust,
        entries: project_entries(&raw, gens, redactor),
        message: None,
    })
}

/// Verifies `updates` against a fresh `hooks/list` and writes one atomic `hooks.state` upsert on
/// an already-initialized Codex app-server [`Connection`].
pub(crate) async fn update_hooks_on_conn(
    conn: &Connection,
    config_home: &Path,
    cwds: &[String],
    updates: &[CodexHookStateUpdate],
    bypass_hook_trust: bool,
    gens: &HooksGenerations,
    redactor: &Redactor,
) -> Result<CodexHooksResult, EngineError> {
    validate_updates(updates)?;
    let Some(raw_before) = fetch_raw_hooks_on_conn(conn, cwds).await? else {
        return Ok(CodexHooksResult {
            status: CodexHooksStatus::Unsupported,
            bypass_hook_trust,
            entries: Vec::new(),
            message: Some("Installed Codex CLI does not support hooks/list.".into()),
        });
    };

    let mut by_id: HashMap<String, &RawHookMetadata> = HashMap::new();
    for entry in &raw_before {
        for hook in &entry.hooks {
            by_id.insert(gens.hook_id(&hook.key), hook);
        }
    }

    let mut state_table = Map::with_capacity(updates.len());
    for update in updates {
        let Some(live) = by_id.get(&update.hook_id).copied() else {
            return Ok(CodexHooksResult {
                status: CodexHooksStatus::Conflict,
                bypass_hook_trust,
                entries: project_entries(&raw_before, gens, redactor),
                message: Some(
                    "One or more hooks changed or are no longer present. Review the refreshed list and try again."
                        .into(),
                ),
            });
        };
        if live.is_managed {
            return Err(EngineError::NotAllowed(
                "Managed hooks cannot be modified.".into(),
            ));
        }
        if let Some(expected_hash) = update.trusted_hash.as_deref()
            && expected_hash != live.current_hash
        {
            return Ok(CodexHooksResult {
                status: CodexHooksStatus::Conflict,
                bypass_hook_trust,
                entries: project_entries(&raw_before, gens, redactor),
                message: Some(
                    "One or more hooks changed since you reviewed them. Review the refreshed list and try again."
                        .into(),
                ),
            });
        }
        // Refuse raw keys with leading/trailing whitespace: Codex trims keys when reading state
        // (hooks/src/config_rules.rs), so writing an untrimmed key would silently fail to apply.
        if live.key.trim() != live.key || live.key.is_empty() {
            return Err(EngineError::NotAllowed(
                "Hook key cannot be persisted safely.".into(),
            ));
        }
        let mut entry_patch = Map::new();
        if let Some(hash) = update.trusted_hash.as_deref() {
            entry_patch.insert("trusted_hash".into(), Value::String(hash.to_owned()));
        }
        if let Some(enabled) = update.enabled {
            entry_patch.insert("enabled".into(), Value::Bool(enabled));
        }
        state_table.insert(live.key.clone(), Value::Object(entry_patch));
    }

    let batch_params = json!({
        "edits": [{
            "keyPath": "hooks.state",
            "value": Value::Object(state_table),
            "mergeStrategy": "upsert",
        }],
        "filePath": Value::Null,
        "expectedVersion": Value::Null,
        "reloadUserConfig": true,
    });

    let write_value = match conn.request_value("config/batchWrite", &batch_params).await {
        Ok(value) => value,
        Err(ref err) if is_method_not_found(err) => {
            return Ok(CodexHooksResult {
                status: CodexHooksStatus::Unsupported,
                bypass_hook_trust,
                entries: project_entries(&raw_before, gens, redactor),
                message: Some("Installed Codex CLI does not support config/batchWrite.".into()),
            });
        }
        Err(CallError::Rpc(rpc)) => {
            return Err(EngineError::Unavailable(redactor.diagnostic(&format!(
                "Could not update Codex hook settings: {}",
                rpc.message
            ))));
        }
        Err(CallError::Deadline { .. }) => {
            return Err(EngineError::Unavailable(
                "Updating Codex hook settings timed out.".into(),
            ));
        }
        Err(_) => {
            return Err(EngineError::Unavailable(
                "Could not update Codex hook settings.".into(),
            ));
        }
    };

    let write_response: RawConfigWriteResponse =
        serde_json::from_value(write_value).map_err(|_| {
            EngineError::Unavailable("Codex returned an invalid config/batchWrite response.".into())
        })?;

    let is_overridden = write_response.status == "okOverridden";
    if !is_overridden {
        gens.bump(config_home);
    }

    let refreshed = fetch_raw_hooks_on_conn(conn, cwds)
        .await
        .ok()
        .flatten()
        .map(|raw| project_entries(&raw, gens, redactor))
        .unwrap_or_else(|| project_entries(&raw_before, gens, redactor));

    if is_overridden {
        Ok(CodexHooksResult {
            status: CodexHooksStatus::Overridden,
            bypass_hook_trust,
            entries: refreshed,
            message: Some(
                "Another config layer overrides these hook settings and must be changed before approval can take effect."
                    .into(),
            ),
        })
    } else {
        Ok(CodexHooksResult {
            status: CodexHooksStatus::Ok,
            bypass_hook_trust,
            entries: refreshed,
            message: None,
        })
    }
}

async fn run_with_app_server<F, Fut>(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    cwds: &[String],
    purpose: Purpose,
    f: F,
) -> Result<CodexHooksResult, EngineError>
where
    F: FnOnce(Connection, Redactor, bool, PathBuf) -> Fut,
    Fut: std::future::Future<Output = Result<CodexHooksResult, EngineError>>,
{
    let layout = instance_layout(options, Some(target));
    if let Some(layout) = layout.as_ref() {
        materialize(layout)
            .map_err(|_| EngineError::Unavailable("Could not prepare provider home.".into()))?;
    }
    let config_home = resolved_config_home(options, Some(target));
    let effective_options = instance_options(options, target.launch.as_ref());
    let bypass_hook_trust = launch_bypasses_hook_trust(&effective_options);
    let redactor = Redactor::for_layout(layout.as_ref());
    let launch_cwd = cwds
        .first()
        .map(PathBuf::from)
        .or_else(|| config_home.is_dir().then(|| config_home.clone()))
        .unwrap_or_else(std::env::temp_dir);
    let mut launch = base_launch(
        &effective_options,
        &effective_options.program,
        launch_cwd,
        layout.as_ref(),
    );
    launch.kill_grace = FORCE_KILL_AFTER;
    fence::set(&mut launch, options, Some(target), purpose)
        .map_err(|reason| EngineError::Unavailable(redactor.diagnostic(&reason)))?;

    // The same startup retry as sessions and the workspace probe (#6136): a broken PATH shim (the
    // Codex npm launcher without its platform package, seen on Windows) must not hide hooks while
    // threads still start through the next candidate. Only spawn failures and a transport closed
    // before the initialize answer move on; nothing is sent to a candidate after that.
    let deadline = tokio::time::Instant::now() + HOOKS_RPC_TIMEOUT;
    let timed_out = || EngineError::Unavailable("Codex hooks request timed out.".into());
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
    let mut exchange = Some(f);
    loop {
        let Some(candidate) = attempts.next() else {
            return Err(EngineError::Unavailable(format!(
                "Could not start Codex hooks probe.{}",
                attempts.tried_suffix()
            )));
        };
        let mut child = match ChildProcess::start(&candidate).await {
            Ok(child) => child,
            Err(_) => {
                attempts.failed("could not start");
                if attempts.has_more() {
                    continue;
                }
                return Err(EngineError::Unavailable(format!(
                    "Could not start Codex hooks probe.{}",
                    attempts.tried_suffix()
                )));
            }
        };
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.terminate_group().await;
            return Err(EngineError::Unavailable(
                "Codex hooks probe has no stdio.".into(),
            ));
        };
        let (conn, mut inbound) =
            Connection::start_with(stdin, stdout, None, effective_options.transport.clone());
        let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
        let initialized = tokio::time::timeout_at(
            deadline,
            conn.request_value(
                methods::INITIALIZE,
                &InitializeParams::goat(&effective_options.client_version),
            ),
        )
        .await;
        let failure = match initialized {
            Ok(Ok(_)) => None,
            Ok(Err(CallError::Closed)) => Some(true),
            Ok(Err(_)) => Some(false),
            Err(_) => {
                conn.close_input();
                child.terminate_group().await;
                drain.abort();
                return Err(timed_out());
            }
        };
        if let Some(closed) = failure {
            conn.close_input();
            child.terminate_group().await;
            drain.abort();
            if closed {
                attempts.closed(None);
                if attempts.has_more() {
                    continue;
                }
            }
            return Err(EngineError::Unavailable(format!(
                "Could not initialize Codex app-server.{}",
                attempts.tried_suffix()
            )));
        }
        attempts.started();
        let Some(run) = exchange.take() else {
            conn.close_input();
            child.terminate_group().await;
            drain.abort();
            return Err(EngineError::Unavailable(
                "Codex hooks probe ran twice.".into(),
            ));
        };
        let answer = tokio::time::timeout_at(deadline, async {
            conn.notify(methods::INITIALIZED, &Value::Null)
                .map_err(|_| {
                    EngineError::Unavailable("Could not send Codex initialized notice.".into())
                })?;
            run(conn.clone(), redactor, bypass_hook_trust, config_home).await
        })
        .await;
        conn.close_input();
        child.terminate_group().await;
        drain.abort();
        return answer.unwrap_or_else(|_| Err(timed_out()));
    }
}

/// Lists Codex lifecycle hooks for `target` and `cwds` using a short-lived Codex app-server.
pub async fn list_hooks(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    cwds: &[String],
    gens: &Arc<HooksGenerations>,
) -> Result<CodexHooksResult, EngineError> {
    let cwds_owned = cwds.to_vec();
    let gens = Arc::clone(gens);
    run_with_app_server(
        options,
        target,
        cwds,
        Purpose::Helper,
        move |conn, redactor, bypass, _| async move {
            list_hooks_on_conn(&conn, &cwds_owned, bypass, &gens, &redactor).await
        },
    )
    .await
}

/// Verifies and applies Codex hook trust/enablement updates atomically via `config/batchWrite`.
pub async fn update_hooks(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    cwds: &[String],
    updates: &[CodexHookStateUpdate],
    gens: &Arc<HooksGenerations>,
) -> Result<CodexHooksResult, EngineError> {
    validate_updates(updates)?;
    let cwds_owned = cwds.to_vec();
    let updates_owned = updates.to_vec();
    let gens = Arc::clone(gens);
    run_with_app_server(
        options,
        target,
        cwds,
        Purpose::Settings,
        move |conn, redactor, bypass, config_home| async move {
            update_hooks_on_conn(
                &conn,
                &config_home,
                &cwds_owned,
                &updates_owned,
                bypass,
                &gens,
                &redactor,
            )
            .await
        },
    )
    .await
}

#[cfg(test)]
#[path = "hooks_tests.rs"]
mod tests;
