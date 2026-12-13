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
        }
    }

    #[cfg(test)]
    pub(crate) fn with_salt(salt: [u8; 32]) -> Self {
        Self {
            salt,
            counters: Mutex::new(HashMap::new()),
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
        self.counter(config_home).fetch_add(1, Ordering::AcqRel) + 1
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
        None => {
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
            env("CODEX_HOME").unwrap_or_else(|| {
                env("HOME")
                    .or_else(|| env("USERPROFILE"))
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".codex")
            })
        }
    };
    canonical_or_owned(&raw)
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
    match conn
        .request_value("hooks/list", &hooks_list_params(cwds))
        .await
    {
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

    let mut child = ChildProcess::spawn(&launch)
        .map_err(|_| EngineError::Unavailable("Could not start Codex hooks probe.".into()))?;
    let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        child.terminate_group().await;
        return Err(EngineError::Unavailable(
            "Codex hooks probe has no stdio.".into(),
        ));
    };
    let (conn, mut inbound) =
        Connection::start_with(stdin, stdout, None, effective_options.transport.clone());
    let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });

    let exchange = async {
        let _: Value = conn
            .request_value(
                methods::INITIALIZE,
                &InitializeParams::goat(&effective_options.client_version),
            )
            .await
            .map_err(|_| {
                EngineError::Unavailable("Could not initialize Codex app-server.".into())
            })?;
        conn.notify(methods::INITIALIZED, &Value::Null)
            .map_err(|_| {
                EngineError::Unavailable("Could not send Codex initialized notice.".into())
            })?;
        f(conn.clone(), redactor, bypass_hook_trust, config_home).await
    };

    let answer = tokio::time::timeout(HOOKS_RPC_TIMEOUT, exchange).await;
    conn.close_input();
    child.terminate_group().await;
    drain.abort();
    match answer {
        Ok(result) => result,
        Err(_) => Err(EngineError::Unavailable(
            "Codex hooks request timed out.".into(),
        )),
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
mod tests {
    use super::*;
    use crate::home_layout::HomeLayout;
    use crate::transport::TransportConfig;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[allow(clippy::too_many_arguments)] // reason: unit-test JSON-RPC fixture builder for HookMetadata payloads
    fn sample_hook(
        key: &str,
        event: &str,
        command: &str,
        source_path: &str,
        source: &str,
        hash: &str,
        trust_status: &str,
        enabled: bool,
        is_managed: bool,
    ) -> Value {
        json!({
            "key": key,
            "eventName": event,
            "handlerType": "command",
            "command": command,
            "async": false,
            "matcher": "Bash",
            "timeoutSec": 30,
            "statusMessage": "Run project check",
            "additionalContextLimit": null,
            "sourcePath": source_path,
            "source": source,
            "pluginId": null,
            "environmentId": null,
            "displayOrder": 0,
            "enabled": enabled,
            "isManaged": is_managed,
            "currentHash": hash,
            "trustStatus": trust_status,
        })
    }

    async fn with_in_memory_server<F, Fut>(
        handler: impl Fn(String, Value) -> Value + Send + Sync + 'static,
        body: F,
    ) where
        F: FnOnce(Connection) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let (client_in, server_in) = tokio::io::duplex(64 * 1024);
        let (server_out, client_out) = tokio::io::duplex(64 * 1024);
        let (conn, mut inbound) =
            Connection::start_with(client_in, client_out, None, TransportConfig::default());
        let drain = tokio::spawn(async move { while inbound.recv().await.is_some() {} });
        let server = tokio::spawn(async move {
            let mut reader = BufReader::new(server_in).lines();
            let mut writer = server_out;
            while let Ok(Some(line)) = reader.next_line().await {
                let req: Value = serde_json::from_str(&line).expect("valid json");
                let Some(id) = req.get("id").cloned() else {
                    continue;
                };
                let method = req
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let mut reply = handler(method, params);
                if let Some(obj) = reply.as_object_mut() {
                    obj.insert("id".into(), id);
                }
                let encoded = serde_json::to_string(&reply).expect("encode reply");
                writer
                    .write_all(format!("{encoded}\n").as_bytes())
                    .await
                    .expect("write reply");
                writer.flush().await.expect("flush reply");
            }
        });
        body(conn.clone()).await;
        conn.close_input();
        let _ = server.await;
        drain.abort();
    }

    #[tokio::test]
    async fn list_hides_raw_key_and_redacts_private_home_and_secrets() {
        let gens = HooksGenerations::with_salt([7u8; 32]);
        let layout = HomeLayout::AuthOverlay {
            shared: PathBuf::from("/shared/codex"),
            effective: PathBuf::from("/private/provider-homes/codex-work"),
        };
        let redactor = Redactor::for_layout(Some(&layout));
        let raw_key = "file:/private/provider-homes/codex-work/hooks.json:pre_tool_use:0:0";
        let hook = sample_hook(
            raw_key,
            "preToolUse",
            "/private/provider-homes/codex-work/run.sh --token sk-1234567890abcdef1234567890abcdef",
            "/private/provider-homes/codex-work/hooks.json",
            "user",
            "declhash/contenthash",
            "untrusted",
            true,
            false,
        );
        with_in_memory_server(
            move |method, _| {
                assert_eq!(method, "hooks/list");
                json!({
                    "result": {
                        "data": [{
                            "cwd": "/workspace/app",
                            "hooks": [hook.clone()],
                            "warnings": ["Warning in /private/provider-homes/codex-work/hooks.json"],
                            "errors": [{
                                "path": "/private/provider-homes/codex-work/bad.json",
                                "message": "failed with sk-1234567890abcdef1234567890abcdef"
                            }]
                        }]
                    }
                })
            },
            |conn| async move {
                let res = list_hooks_on_conn(
                    &conn,
                    &["/workspace/app".into()],
                    false,
                    &gens,
                    &redactor,
                )
                .await
                .expect("list ok");
                assert_eq!(res.status, CodexHooksStatus::Ok);
                let serialized = serde_json::to_string(&res).expect("json");
                assert!(!serialized.contains("/private/provider-homes/codex-work"));
                assert!(!serialized.contains("sk-1234567890abcdef"));
                assert!(!serialized.contains(raw_key));
                assert!(res.entries[0].hooks[0].hook_id.starts_with("codex_hook_"));
                assert_eq!(res.entries[0].hooks[0].current_hash, "declhash/contenthash");
            },
        )
        .await;
    }

    #[tokio::test]
    async fn atomic_trust_all_upserts_hooks_state_preserves_siblings_and_bumps_generation() {
        let gens = HooksGenerations::with_salt([9u8; 32]);
        let redactor = Redactor::default();
        let config_home = PathBuf::from("/tmp/codex-shared-home");
        assert_eq!(gens.current(&config_home), 0);

        let key_a = "file:/workspace/.codex/hooks.json:pre_tool_use:0:0";
        let key_b = "file:/workspace/.codex/hooks.json:stop:0:0";
        let state = Arc::new(Mutex::new(json!({
            "file:/other/hooks.json:stop:0:0": {
                "trusted_hash": "sib_decl",
                "trusted_content_hash": "sib_content",
                "enabled": false
            }
        })));
        let state_srv = Arc::clone(&state);

        with_in_memory_server(
            move |method, params| match method.as_str() {
                "hooks/list" => {
                    let st = state_srv.lock().unwrap();
                    let status_for = |k: &str, h: &str| {
                        let (decl, content) = h.split_once('/').unwrap();
                        match st.get(k) {
                            Some(entry)
                                if entry.get("trusted_hash").and_then(Value::as_str) == Some(decl)
                                    && entry.get("trusted_content_hash").and_then(Value::as_str)
                                        == Some(content) =>
                            {
                                "trusted"
                            }
                            _ => "untrusted",
                        }
                    };
                    json!({
                        "result": {
                            "data": [{
                                "cwd": "/workspace",
                                "hooks": [
                                    sample_hook(key_a, "preToolUse", "echo a", "/workspace/.codex/hooks.json", "project", "declA/contentA", status_for(key_a, "declA/contentA"), true, false),
                                    sample_hook(key_b, "stop", "echo b", "/workspace/.codex/hooks.json", "project", "declB/contentB", status_for(key_b, "declB/contentB"), true, false),
                                ],
                                "warnings": [],
                                "errors": []
                            }]
                        }
                    })
                }
                "config/batchWrite" => {
                    let edits = params["edits"].as_array().expect("edits array");
                    assert_eq!(edits.len(), 1, "must be one atomic hooks.state table upsert");
                    assert_eq!(edits[0]["keyPath"], "hooks.state");
                    assert_eq!(edits[0]["mergeStrategy"], "upsert");
                    assert_eq!(params["reloadUserConfig"], true);
                    let mut st = state_srv.lock().unwrap();
                    let table = st.as_object_mut().unwrap();
                    for (k, v) in edits[0]["value"].as_object().unwrap() {
                        let entry = table.entry(k.clone()).or_insert_with(|| json!({}));
                        let obj = entry.as_object_mut().unwrap();
                        if let Some(h) = v.get("trusted_hash").and_then(Value::as_str) {
                            let (decl, content) = h.split_once('/').unwrap();
                            obj.insert("trusted_hash".into(), json!(decl));
                            obj.insert("trusted_content_hash".into(), json!(content));
                        }
                        if let Some(en) = v.get("enabled") {
                            obj.insert("enabled".into(), en.clone());
                        }
                    }
                    json!({ "result": { "status": "ok", "version": "v2" } })
                }
                other => panic!("unexpected method {other}"),
            },
            |conn| {
                let state = Arc::clone(&state);
                async move {
                    let listed =
                        list_hooks_on_conn(&conn, &["/workspace".into()], false, &gens, &redactor)
                            .await
                            .unwrap();
                    let updates: Vec<CodexHookStateUpdate> = listed.entries[0]
                        .hooks
                        .iter()
                        .map(|h| CodexHookStateUpdate {
                            hook_id: h.hook_id.clone(),
                            trusted_hash: Some(h.current_hash.clone()),
                            enabled: None,
                        })
                        .collect();
                    let updated = update_hooks_on_conn(
                        &conn,
                        &config_home,
                        &["/workspace".into()],
                        &updates,
                        false,
                        &gens,
                        &redactor,
                    )
                    .await
                    .unwrap();
                    assert_eq!(updated.status, CodexHooksStatus::Ok);
                    assert!(
                        updated.entries[0]
                            .hooks
                            .iter()
                            .all(|h| h.trust_status == CodexHookTrustStatus::Trusted)
                    );
                    assert_eq!(gens.current(&config_home), 1);
                    // Sibling hook state preserved by recursive upsert!
                    let st = state.lock().unwrap();
                    assert_eq!(st["file:/other/hooks.json:stop:0:0"]["enabled"], false);
                    assert_eq!(
                        st["file:/other/hooks.json:stop:0:0"]["trusted_content_hash"],
                        "sib_content"
                    );
                }
            },
        )
        .await;
    }

    #[tokio::test]
    async fn stale_hash_conflict_and_managed_hook_refused_before_batch_write() {
        let gens = HooksGenerations::with_salt([3u8; 32]);
        let redactor = Redactor::default();
        let config_home = PathBuf::from("/tmp/codex-conflict-home");
        let write_called = Arc::new(AtomicU64::new(0));
        let write_called_srv = Arc::clone(&write_called);

        let key_proj = "file:/repo/.codex/hooks.json:pre_tool_use:0:0";
        let key_managed = "file:/etc/codex/hooks.json:pre_tool_use:0:0";

        with_in_memory_server(
            move |method, _| match method.as_str() {
                "hooks/list" => json!({
                    "result": {
                        "data": [{
                            "cwd": "/repo",
                            "hooks": [
                                sample_hook(key_proj, "preToolUse", "echo v2", "/repo/.codex/hooks.json", "project", "decl/v2", "modified", true, false),
                                sample_hook(key_managed, "preToolUse", "echo org", "/etc/codex/hooks.json", "mdm", "decl/org", "managed", true, true),
                            ],
                            "warnings": [],
                            "errors": []
                        }]
                    }
                }),
                "config/batchWrite" => {
                    write_called_srv.fetch_add(1, Ordering::SeqCst);
                    json!({ "result": { "status": "ok", "version": "v2" } })
                }
                other => panic!("unexpected method {other}"),
            },
            |conn| async move {
                // 1. Stale hash -> Conflict, no write, generation unchanged.
                let stale = update_hooks_on_conn(
                    &conn,
                    &config_home,
                    &["/repo".into()],
                    &[CodexHookStateUpdate {
                        hook_id: gens.hook_id(key_proj),
                        trusted_hash: Some("decl/v1".into()),
                        enabled: None,
                    }],
                    false,
                    &gens,
                    &redactor,
                )
                .await
                .unwrap();
                assert_eq!(stale.status, CodexHooksStatus::Conflict);
                assert_eq!(write_called.load(Ordering::SeqCst), 0);
                assert_eq!(gens.current(&config_home), 0);

                // 2. Managed hook -> NotAllowed error, no write.
                let err = update_hooks_on_conn(
                    &conn,
                    &config_home,
                    &["/repo".into()],
                    &[CodexHookStateUpdate {
                        hook_id: gens.hook_id(key_managed),
                        trusted_hash: None,
                        enabled: Some(false),
                    }],
                    false,
                    &gens,
                    &redactor,
                )
                .await
                .unwrap_err();
                assert!(matches!(err, EngineError::NotAllowed(_)));
                assert_eq!(write_called.load(Ordering::SeqCst), 0);
            },
        )
        .await;
    }

    #[tokio::test]
    async fn ok_overridden_does_not_bump_generation_and_unsupported_maps_32601() {
        let gens = HooksGenerations::with_salt([5u8; 32]);
        let redactor = Redactor::default();
        let config_home = PathBuf::from("/tmp/codex-override-home");
        let key = "file:/repo/.codex/hooks.json:pre_tool_use:0:0";

        let gens_ref = &gens;
        let redactor_ref = &redactor;
        let config_home_ref = &config_home;

        with_in_memory_server(
            move |method, _| match method.as_str() {
                "hooks/list" => json!({
                    "result": {
                        "data": [{
                            "cwd": "/repo",
                            "hooks": [
                                sample_hook(key, "preToolUse", "echo hi", "/repo/.codex/hooks.json", "project", "decl/h1", "untrusted", true, false)
                            ],
                            "warnings": [],
                            "errors": []
                        }]
                    }
                }),
                "config/batchWrite" => {
                    json!({ "result": { "status": "okOverridden", "version": "v2" } })
                }
                other => panic!("unexpected method {other}"),
            },
            |conn| async move {
                let res = update_hooks_on_conn(
                    &conn,
                    config_home_ref,
                    &["/repo".into()],
                    &[CodexHookStateUpdate {
                        hook_id: gens_ref.hook_id(key),
                        trusted_hash: Some("decl/h1".into()),
                        enabled: None,
                    }],
                    false,
                    gens_ref,
                    redactor_ref,
                )
                .await
                .unwrap();
                assert_eq!(res.status, CodexHooksStatus::Overridden);
                assert_eq!(gens_ref.current(config_home_ref), 0);
            },
        )
        .await;

        // Method-not-found (-32601) maps to Unsupported cleanly.
        with_in_memory_server(
            |_, _| json!({ "error": { "code": -32601, "message": "Method not found" } }),
            |conn| async move {
                let res = list_hooks_on_conn(&conn, &[], false, gens_ref, redactor_ref)
                    .await
                    .unwrap();
                assert_eq!(res.status, CodexHooksStatus::Unsupported);
                assert!(res.entries.is_empty());
            },
        )
        .await;
    }

    #[test]
    fn validate_updates_enforces_bounds_and_charset() {
        assert!(validate_updates(&[]).is_err());
        let valid_id = HooksGenerations::with_salt([1u8; 32]).hook_id("k");
        assert!(
            validate_updates(&[CodexHookStateUpdate {
                hook_id: "not-a-hook-id".into(),
                trusted_hash: Some("abc/def".into()),
                enabled: None,
            }])
            .is_err()
        );
        assert!(
            validate_updates(&[CodexHookStateUpdate {
                hook_id: valid_id.clone(),
                trusted_hash: Some("bad\nhash".into()),
                enabled: None,
            }])
            .is_err()
        );
        assert!(
            validate_updates(&[CodexHookStateUpdate {
                hook_id: valid_id.clone(),
                trusted_hash: Some("bad\"quote".into()),
                enabled: None,
            }])
            .is_err()
        );
        assert!(
            validate_updates(&[CodexHookStateUpdate {
                hook_id: valid_id.clone(),
                trusted_hash: None,
                enabled: None,
            }])
            .is_err()
        );
        assert!(
            validate_updates(&[CodexHookStateUpdate {
                hook_id: valid_id.clone(),
                trusted_hash: Some("sha256:abc/sha256:def".into()),
                enabled: Some(true),
            }])
            .is_ok()
        );
        // Reject > 512 updates.
        let too_many: Vec<_> = (0..=MAX_CODEX_HOOK_UPDATES)
            .map(|i| CodexHookStateUpdate {
                hook_id: HooksGenerations::with_salt([1u8; 32]).hook_id(&format!("k{i}")),
                trusted_hash: Some("a/b".into()),
                enabled: None,
            })
            .collect();
        assert!(validate_updates(&too_many).is_err());
    }

    #[test]
    fn start_params_never_sets_bypass_hook_trust_in_any_runtime_mode() {
        use crate::protocol::client::ThreadOptions;
        for (approval, sandbox) in [
            ("on-request", "workspace-write"),
            ("never", "workspace-write"),
            ("never", "danger-full-access"),
        ] {
            let opts = ThreadOptions {
                model: Some("gpt-6.1-terra".into()),
                cwd: "/tmp".into(),
                approval_policy: Some(approval.into()),
                sandbox: Some(sandbox.into()),
                ..Default::default()
            };
            let params = opts.start_params();
            let serialized = serde_json::to_string(&params).unwrap();
            assert!(
                !serialized.contains("bypass_hook_trust"),
                "start_params for ({approval}, {sandbox}) must never set bypass_hook_trust"
            );
        }
    }

    #[test]
    fn overlay_and_default_instances_share_resolved_config_home() {
        let shared = PathBuf::from("/tmp/shared-codex-home");
        let overlay = PathBuf::from("/tmp/overlay-codex-home");
        let default_target = ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
            shared_home: Some(shared.clone()),
            home: None,
            launch: None,
            server_url: None,
            server_password: None,
        };
        let overlay_target = ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("codex-work"),
            shared_home: Some(shared),
            home: Some(overlay),
            launch: None,
            server_url: None,
            server_password: None,
        };
        let opts = CodexEngineOptions::default();
        assert_eq!(
            resolved_config_home(&opts, Some(&default_target)),
            resolved_config_home(&opts, Some(&overlay_target))
        );
    }
}
