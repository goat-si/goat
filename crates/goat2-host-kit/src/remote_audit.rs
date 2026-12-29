//! Owner-only remote invocation audit log (`<data_dir>/audit/remote-calls.jsonl`).
//!
//! Security invariants:
//! - Writes strictly to `<data_dir>/audit/remote-calls.jsonl` with owner-only permissions
//!   (`0o700` directory, `0o600` active and rotated files on Unix; protected owner-only DACL on
//!   Windows via `goat2_engine_api::private_fs`).
//! - Fails closed on any symlink / Windows reparse point / non-regular file at the audit
//!   directory, active log file, or rotated archive slot before creating, rewriting, rotating, or
//!   appending.
//! - Rewrites any wider-permission regular non-symlink file into a freshly created private file
//!   before appending (never inheriting wider permissions).
//! - Enforces atomic size-based rotation (`4 MiB x 5` by default: active `remote-calls.jsonl`
//!   plus rotated `remote-calls.jsonl.1`..`remote-calls.jsonl.4`, max 5 files / 20 MiB),
//!   serialized per canonical audit path.
//! - Enforces a **strict source-level metadata allowlist** (`timestamp`, `surface`,
//!   `callerNodeId`, `callerRole`, `action`, `targetThreadId`, `targetProjectId`, `outcome`,
//!   `errorCode`) — prompts, file contents, secrets, env vars, and raw arguments are structurally
//!   excluded and rejected by identifier sanitization.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use goat2_engine_api::private_fs;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Subdirectory under `<data_dir>` holding owner-only audit logs (`0o700`).
pub const REMOTE_AUDIT_DIR_NAME: &str = "audit";
/// Active JSONL filename inside `<data_dir>/audit/` (`0o600`).
pub const REMOTE_AUDIT_FILE_NAME: &str = "remote-calls.jsonl";
/// Default per-file rotation threshold: 4 MiB.
pub const REMOTE_AUDIT_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Default total retained files (active file + `.1`..`.4` = 5 files, 20 MiB cap).
pub const REMOTE_AUDIT_MAX_FILES: usize = 5;

const MAX_IDENTIFIER_LEN: usize = 128;
const MAX_SHORT_TOKEN_LEN: usize = 64;
/// Bounded queue capacity for the dedicated background remote audit writer thread.
const AUDIT_WRITER_QUEUE_CAPACITY: usize = 4096;
/// Maximum number of queued audit commands drained per batch on the background writer thread.
const AUDIT_WRITER_MAX_BATCH: usize = 128;
/// Maximum time buffered read-only audit lines remain unsynced before a periodic `sync_data()`.
const AUDIT_PERIODIC_SYNC_INTERVAL: Duration = Duration::from_secs(5);

static DROPPED_AUDIT_RECORDS: AtomicU64 = AtomicU64::new(0);

/// Remote invocation ingress surface recorded in [`RemoteAuditRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuditSurface {
    PeerRpc,
    RemoteMcp,
    PeerMcpProxy,
    ThreadDispatch,
}

impl RemoteAuditSurface {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw {
            "peer_rpc" => Self::PeerRpc,
            "remote_mcp" => Self::RemoteMcp,
            "peer_mcp_proxy" => Self::PeerMcpProxy,
            "thread_dispatch" => Self::ThreadDispatch,
            _ => Self::PeerRpc,
        }
    }
}

/// Coarse invocation outcome recorded in [`RemoteAuditRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuditOutcome {
    Ok,
    Denied,
    Error,
    Timeout,
}

impl RemoteAuditOutcome {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw {
            "ok" => Self::Ok,
            "denied" => Self::Denied,
            "timeout" => Self::Timeout,
            _ => Self::Error,
        }
    }
}

/// Source-level allowlisted metadata input for one remote invocation audit record.
///
/// Contains NO fields for prompts, message text, file contents, secrets, environment variables, or
/// raw JSON arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAuditInput {
    pub surface: RemoteAuditSurface,
    pub caller_node_id: String,
    pub caller_role: String,
    pub action: String,
    pub target_thread_id: Option<String>,
    pub target_project_id: Option<String>,
    pub outcome: RemoteAuditOutcome,
    pub error_code: Option<String>,
}

/// Strictly allowlisted JSONL record persisted to `<data_dir>/audit/remote-calls.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAuditRecord {
    pub timestamp: String,
    pub surface: RemoteAuditSurface,
    pub caller_node_id: String,
    pub caller_role: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_project_id: Option<String>,
    pub outcome: RemoteAuditOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

impl RemoteAuditRecord {
    /// Construct a sanitized, allowlisted audit record from typed metadata.
    pub fn from_input(input: RemoteAuditInput) -> Self {
        Self::from_input_at(crate::util::now_rfc3339(), input)
    }

    /// Construct a sanitized, allowlisted audit record with an explicit RFC 3339 timestamp.
    pub fn from_input_at(timestamp: String, input: RemoteAuditInput) -> Self {
        Self {
            timestamp: sanitize_timestamp(&timestamp),
            surface: input.surface,
            caller_node_id: sanitize_audit_identifier(&input.caller_node_id, MAX_IDENTIFIER_LEN)
                .unwrap_or_else(|| "unknown".to_owned()),
            caller_role: sanitize_audit_identifier(&input.caller_role, MAX_SHORT_TOKEN_LEN)
                .unwrap_or_else(|| "unknown".to_owned()),
            action: sanitize_audit_identifier(&input.action, MAX_IDENTIFIER_LEN)
                .unwrap_or_else(|| "unknown".to_owned()),
            target_thread_id: input
                .target_thread_id
                .as_deref()
                .and_then(|s| sanitize_audit_identifier(s, MAX_IDENTIFIER_LEN)),
            target_project_id: input
                .target_project_id
                .as_deref()
                .and_then(|s| sanitize_audit_identifier(s, MAX_IDENTIFIER_LEN)),
            outcome: input.outcome,
            error_code: input
                .error_code
                .as_deref()
                .and_then(|s| sanitize_audit_identifier(s, MAX_SHORT_TOKEN_LEN)),
        }
    }

    /// Extract ONLY allowlisted metadata keys from an untrusted JSON object, stripping all
    /// non-allowlisted fields (prompts, args, file contents, secrets, env vars, etc.).
    pub fn from_untrusted_metadata(raw: &Value) -> Self {
        let str_field = |key: &str| raw.get(key).and_then(Value::as_str);
        let surface = str_field("surface")
            .map(RemoteAuditSurface::from_str_lossy)
            .unwrap_or(RemoteAuditSurface::PeerRpc);
        let outcome = str_field("outcome")
            .map(RemoteAuditOutcome::from_str_lossy)
            .unwrap_or(RemoteAuditOutcome::Error);
        let input = RemoteAuditInput {
            surface,
            caller_node_id: str_field("callerNodeId").unwrap_or("unknown").to_owned(),
            caller_role: str_field("callerRole").unwrap_or("unknown").to_owned(),
            action: str_field("action")
                .or_else(|| str_field("method"))
                .unwrap_or("unknown")
                .to_owned(),
            target_thread_id: str_field("targetThreadId")
                .or_else(|| str_field("threadId"))
                .map(str::to_owned),
            target_project_id: str_field("targetProjectId")
                .or_else(|| str_field("projectId"))
                .map(str::to_owned),
            outcome,
            error_code: str_field("errorCode").map(str::to_owned),
        };
        match str_field("timestamp") {
            Some(ts) => Self::from_input_at(ts.to_owned(), input),
            None => Self::from_input(input),
        }
    }
}

/// Validate a single allowlisted metadata identifier (`[A-Za-z0-9_.:/-]`, length `1..=max_len`,
/// rejecting control chars, whitespace, secret-like prefixes, and arbitrary payloads).
pub fn sanitize_audit_identifier(raw: &str, max_len: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > max_len {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'))
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    for forbidden_prefix in [
        "sk-",
        "g2mcp_",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "eyj",
        "bearer",
    ] {
        if lower.starts_with(forbidden_prefix) {
            return None;
        }
    }
    Some(trimmed.to_owned())
}

/// Extract an optional allowlisted `threadId` or `projectId` from a JSON arguments object without
/// ever touching or retaining any other keys.
pub fn extract_safe_json_id(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .and_then(|s| sanitize_audit_identifier(s, MAX_IDENTIFIER_LEN))
}

fn sanitize_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'.' | b'+' | b'T' | b'Z')
        })
    {
        trimmed.to_owned()
    } else {
        crate::util::now_rfc3339()
    }
}

/// Rotation configuration for [`RemoteAuditLogger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteAuditConfig {
    /// Maximum size of the active file before rotating (default: 4 MiB).
    pub max_file_bytes: u64,
    /// Total files retained including the active file (default: 5 => `.jsonl` + `.1`..`.4`).
    pub max_files: usize,
}

impl Default for RemoteAuditConfig {
    fn default() -> Self {
        Self {
            max_file_bytes: REMOTE_AUDIT_MAX_FILE_BYTES,
            max_files: REMOTE_AUDIT_MAX_FILES,
        }
    }
}

/// Canonical path to `<data_dir>/audit/remote-calls.jsonl`.
pub fn remote_audit_log_path(data_dir: &Path) -> PathBuf {
    data_dir
        .join(REMOTE_AUDIT_DIR_NAME)
        .join(REMOTE_AUDIT_FILE_NAME)
}

/// Canonical path to rotated generation `gen` (`1..max_files`): `remote-calls.jsonl.<gen>`.
pub fn remote_audit_rotated_path(active_path: &Path, generation: usize) -> PathBuf {
    let mut name = active_path.as_os_str().to_os_string();
    name.push(format!(".{generation}"));
    PathBuf::from(name)
}

/// Owner-only, rotating JSONL audit logger for incoming remote invocations.
#[derive(Debug, Clone)]
pub struct RemoteAuditLogger {
    audit_dir: PathBuf,
    active_path: PathBuf,
    config: RemoteAuditConfig,
}

impl RemoteAuditLogger {
    /// Create a logger targeting `<data_dir>/audit/remote-calls.jsonl` with default `4 MiB x 5`
    /// rotation.
    pub fn for_data_dir(data_dir: &Path) -> Self {
        Self::with_config(data_dir, RemoteAuditConfig::default())
    }

    /// Create a logger with an explicit rotation configuration (minimum `max_files = 1`).
    pub fn with_config(data_dir: &Path, mut config: RemoteAuditConfig) -> Self {
        config.max_files = config.max_files.max(1);
        config.max_file_bytes = config.max_file_bytes.max(1);
        let audit_dir = data_dir.join(REMOTE_AUDIT_DIR_NAME);
        let active_path = audit_dir.join(REMOTE_AUDIT_FILE_NAME);
        Self {
            audit_dir,
            active_path,
            config,
        }
    }

    pub fn audit_dir(&self) -> &Path {
        &self.audit_dir
    }

    pub fn active_path(&self) -> &Path {
        &self.active_path
    }

    /// Append one sanitized [`RemoteAuditRecord`] to `<data_dir>/audit/remote-calls.jsonl`.
    pub fn record(&self, input: RemoteAuditInput) -> io::Result<RemoteAuditRecord> {
        let record = RemoteAuditRecord::from_input(input);
        self.append_record(&record)?;
        Ok(record)
    }

    /// Append a pre-built [`RemoteAuditRecord`] under the per-path mutex with symlink checks,
    /// owner-only permissions (`0o600` / Windows owner-only DACL), and atomic size-based rotation.
    pub fn append_record(&self, record: &RemoteAuditRecord) -> io::Result<()> {
        self.append_batch(std::slice::from_ref(&record), true)?;
        Ok(())
    }

    /// Append a batch of pre-built [`RemoteAuditRecord`] values under a single per-path mutex
    /// acquisition, preserving symlink checks, owner-only permissions, and atomic size-based
    /// rotation. Returns `true` if `sync_data()` was executed for the active file (either because
    /// `sync_data` was requested or because a rotation occurred).
    fn append_batch(&self, records: &[&RemoteAuditRecord], sync_data: bool) -> io::Result<bool> {
        if records.is_empty() {
            return Ok(false);
        }

        let mut encoded = Vec::with_capacity(records.len());
        for record in records {
            encoded.push(format!(
                "{}\n",
                serde_json::to_string(record).map_err(io::Error::other)?
            ));
        }

        let lock = path_mutex(&self.audit_dir, REMOTE_AUDIT_FILE_NAME);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        ensure_private_audit_dir(&self.audit_dir)?;
        ensure_private_or_absent_regular_file(&self.active_path, self.config.max_file_bytes)?;

        let mut current_len = match std::fs::symlink_metadata(&self.active_path) {
            Ok(meta) => {
                reject_unsafe_file_metadata(&self.active_path, &meta)?;
                meta.len()
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };

        let mut pending = Vec::<u8>::new();
        let mut did_rotate = false;

        for line in &encoded {
            let line_bytes = line.as_bytes();
            if current_len > 0
                && current_len.saturating_add(line_bytes.len() as u64) > self.config.max_file_bytes
            {
                let mut file = private_fs::open_private_append(&self.active_path)?;
                if !pending.is_empty() {
                    file.write_all(&pending)?;
                    pending.clear();
                }
                // Always sync the outgoing generation before renaming it to `.1`, including when
                // earlier unsynced read-only batches populated `active_path`.
                sync_file_data(&file)?;
                drop(file);
                rotate_locked(&self.active_path, self.config.max_files)?;
                current_len = 0;
                did_rotate = true;
            }
            pending.extend_from_slice(line_bytes);
            current_len = current_len.saturating_add(line_bytes.len() as u64);
        }

        if !pending.is_empty() {
            let mut file = private_fs::open_private_append(&self.active_path)?;
            file.write_all(&pending)?;
            if sync_data || did_rotate {
                sync_file_data(&file)?;
                return Ok(true);
            }
            return Ok(false);
        }

        Ok(did_rotate)
    }

    /// Durably flush the active audit file if it exists, without following symlinks or widening
    /// permissions.
    fn sync_active(&self) -> io::Result<()> {
        let lock = path_mutex(&self.audit_dir, REMOTE_AUDIT_FILE_NAME);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());

        ensure_private_audit_dir(&self.audit_dir)?;
        match std::fs::symlink_metadata(&self.active_path) {
            Ok(meta) => reject_unsafe_file_metadata(&self.active_path, &meta)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
        ensure_private_or_absent_regular_file(&self.active_path, self.config.max_file_bytes)?;
        let file = private_fs::open_private_append(&self.active_path)?;
        sync_file_data(&file)
    }
}

fn sync_file_data(file: &File) -> io::Result<()> {
    file.sync_data()
}

/// Conservative allowlist of read-only remote audit action names whose `Ok` outcomes may be
/// buffered and synced periodically instead of triggering an immediate `sync_data()` barrier.
/// Any unknown, mutating, or non-`Ok` event syncs immediately on the background writer thread.
pub fn is_read_only_audit_action(action: &str) -> bool {
    matches!(
        action,
        "ui_new_thread_options"
            | "ui_list_refs"
            | "fleet_update_report"
            | "host_diagnostics"
            | "brain_fence_confirm"
            | "read_thread"
            | "read_thread_options"
            | "list_threads"
            | "status_thread"
            | "wait_thread"
            | "decision_list"
            | "decision_read"
            | "artifact_open"
            | "artifact_read"
            | "ui_artifact_read"
            | "ui_asset_open"
            | "ui_asset_read"
    ) || action.starts_with("queue_read")
        || action.starts_with("project_read")
        || action.starts_with("surface_read")
}

enum AuditCommand {
    Append {
        data_dir: PathBuf,
        record: RemoteAuditRecord,
        sync_now: bool,
    },
    AppendAndFlush {
        data_dir: PathBuf,
        record: RemoteAuditRecord,
        reply: tokio::sync::oneshot::Sender<()>,
    },
    Flush {
        data_dir: Option<PathBuf>,
        reply: mpsc::SyncSender<()>,
    },
}

struct AuditWriter {
    tx: mpsc::SyncSender<AuditCommand>,
}

impl AuditWriter {
    fn global() -> &'static Self {
        static WRITER: OnceLock<AuditWriter> = OnceLock::new();
        WRITER.get_or_init(Self::spawn)
    }

    fn spawn() -> Self {
        let (tx, rx) = mpsc::sync_channel(AUDIT_WRITER_QUEUE_CAPACITY);
        let spawned = std::thread::Builder::new()
            .name("goat2-remote-audit".into())
            .spawn(move || run_audit_writer(rx, AUDIT_PERIODIC_SYNC_INTERVAL));
        if let Err(err) = spawned {
            tracing::warn!(
                target: "goat2_host_kit::remote_audit",
                kind = ?err.kind(),
                "failed to spawn background remote audit writer thread"
            );
        }
        Self { tx }
    }
}

fn run_audit_writer(rx: mpsc::Receiver<AuditCommand>, sync_interval: Duration) {
    let _ = run_audit_writer_counted(rx, sync_interval);
}

fn run_audit_writer_counted(rx: mpsc::Receiver<AuditCommand>, sync_interval: Duration) -> u64 {
    let mut pending_sync: HashMap<PathBuf, Instant> = HashMap::new();
    let mut batch: Vec<AuditCommand> = Vec::with_capacity(AUDIT_WRITER_MAX_BATCH);
    let mut sync_count = 0u64;

    loop {
        sync_count += flush_due_syncs(&mut pending_sync, sync_interval);
        let first =
            if let Some(next_deadline) = earliest_sync_deadline(&pending_sync, sync_interval) {
                let wait = next_deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(cmd) => cmd,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match rx.recv() {
                    Ok(cmd) => cmd,
                    Err(mpsc::RecvError) => break,
                }
            };

        batch.clear();
        batch.push(first);
        while batch.len() < AUDIT_WRITER_MAX_BATCH {
            match rx.try_recv() {
                Ok(cmd) => batch.push(cmd),
                Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected) => break,
            }
        }

        sync_count += process_audit_batch(&mut batch, &mut pending_sync, sync_interval);
    }

    for (dir, _) in pending_sync.drain() {
        if RemoteAuditLogger::for_data_dir(&dir).sync_active().is_ok() {
            sync_count += 1;
        }
    }
    sync_count
}

fn earliest_sync_deadline(
    pending_sync: &HashMap<PathBuf, Instant>,
    sync_interval: Duration,
) -> Option<Instant> {
    pending_sync
        .values()
        .min()
        .map(|oldest| *oldest + sync_interval)
}

fn flush_due_syncs(pending_sync: &mut HashMap<PathBuf, Instant>, sync_interval: Duration) -> u64 {
    if pending_sync.is_empty() {
        return 0;
    }
    let now = Instant::now();
    let due: Vec<PathBuf> = pending_sync
        .iter()
        .filter(|&(_, since)| now.saturating_duration_since(*since) >= sync_interval)
        .map(|(dir, _)| dir.clone())
        .collect();
    let mut synced = 0u64;
    for dir in due {
        pending_sync.remove(&dir);
        match RemoteAuditLogger::for_data_dir(&dir).sync_active() {
            Ok(()) => synced += 1,
            Err(err) => {
                tracing::warn!(
                    target: "goat2_host_kit::remote_audit",
                    kind = ?err.kind(),
                    "failed periodic sync of remote invocation audit log"
                );
            }
        }
    }
    synced
}

fn process_audit_batch(
    batch: &mut Vec<AuditCommand>,
    pending_sync: &mut HashMap<PathBuf, Instant>,
    sync_interval: Duration,
) -> u64 {
    let mut synced = 0u64;
    let items = std::mem::take(batch);
    let mut iter = items.into_iter().peekable();
    while let Some(cmd) = iter.next() {
        match cmd {
            AuditCommand::Append {
                data_dir,
                record,
                sync_now,
            } => {
                let mut records = vec![record];
                let mut should_sync = sync_now;
                while let Some(AuditCommand::Append {
                    data_dir: next_dir, ..
                }) = iter.peek()
                {
                    if next_dir != &data_dir {
                        break;
                    }
                    if let Some(AuditCommand::Append {
                        record: next_rec,
                        sync_now: next_sync,
                        ..
                    }) = iter.next()
                    {
                        should_sync |= next_sync;
                        records.push(next_rec);
                    }
                }
                if pending_sync
                    .get(&data_dir)
                    .is_some_and(|since| since.elapsed() >= sync_interval)
                {
                    should_sync = true;
                }
                let refs: Vec<&RemoteAuditRecord> = records.iter().collect();
                match RemoteAuditLogger::for_data_dir(&data_dir).append_batch(&refs, should_sync) {
                    Ok(true) => {
                        synced += 1;
                        pending_sync.remove(&data_dir);
                    }
                    Ok(false) => {
                        pending_sync.entry(data_dir).or_insert_with(Instant::now);
                    }
                    Err(err) => {
                        let surface = records[0].surface;
                        tracing::warn!(
                            target: "goat2_host_kit::remote_audit",
                            ?surface,
                            kind = ?err.kind(),
                            "failed to append remote invocation audit record"
                        );
                    }
                }
            }
            AuditCommand::AppendAndFlush {
                data_dir,
                record,
                reply,
            } => {
                let surface = record.surface;
                match RemoteAuditLogger::for_data_dir(&data_dir).append_batch(&[&record], true) {
                    Ok(did_sync) => {
                        if did_sync {
                            synced += 1;
                        }
                        pending_sync.remove(&data_dir);
                    }
                    Err(err) => {
                        tracing::warn!(
                            target: "goat2_host_kit::remote_audit",
                            ?surface,
                            kind = ?err.kind(),
                            "failed to append remote invocation audit record"
                        );
                    }
                }
                let _ = reply.send(());
            }
            AuditCommand::Flush { data_dir, reply } => {
                match data_dir {
                    Some(dir) => {
                        if pending_sync.remove(&dir).is_some() {
                            match RemoteAuditLogger::for_data_dir(&dir).sync_active() {
                                Ok(()) => synced += 1,
                                Err(err) => {
                                    tracing::warn!(
                                        target: "goat2_host_kit::remote_audit",
                                        kind = ?err.kind(),
                                        "failed to flush remote invocation audit log"
                                    );
                                }
                            }
                        }
                    }
                    None => {
                        for (dir, _) in pending_sync.drain() {
                            match RemoteAuditLogger::for_data_dir(&dir).sync_active() {
                                Ok(()) => synced += 1,
                                Err(err) => {
                                    tracing::warn!(
                                        target: "goat2_host_kit::remote_audit",
                                        kind = ?err.kind(),
                                        "failed to flush remote invocation audit log"
                                    );
                                }
                            }
                        }
                    }
                }
                let _ = reply.send(());
            }
        }
    }
    synced
}

/// Best-effort recording helper for production ingress paths: offloads writes off Tokio async
/// worker threads onto the dedicated background audit writer, syncing immediately for mutating,
/// security-sensitive, or non-`Ok` outcomes and batching/periodically syncing read-only polls.
pub fn record_remote_audit_best_effort(data_dir: &Path, input: RemoteAuditInput) {
    let sync_now =
        input.outcome != RemoteAuditOutcome::Ok || !is_read_only_audit_action(&input.action);
    record_remote_audit_best_effort_with_sync(data_dir, input, sync_now);
}

/// Best-effort recording helper with an explicit durability hint (`sync_now = true` for mutating
/// or security-sensitive calls; `false` for read-only polls that sync periodically in the
/// background). Never performs blocking filesystem I/O on the caller thread.
pub fn record_remote_audit_best_effort_with_sync(
    data_dir: &Path,
    input: RemoteAuditInput,
    sync_now: bool,
) {
    let surface = input.surface;
    let record = RemoteAuditRecord::from_input(input);
    let cmd = AuditCommand::Append {
        data_dir: data_dir.to_path_buf(),
        record,
        sync_now,
    };
    if let Err(err) = AuditWriter::global().tx.try_send(cmd) {
        let dropped = DROPPED_AUDIT_RECORDS.fetch_add(1, Ordering::Relaxed) + 1;
        if dropped == 1 || dropped.is_multiple_of(100) {
            tracing::warn!(
                target: "goat2_host_kit::remote_audit",
                ?surface,
                dropped,
                reason = match err {
                    mpsc::TrySendError::Full(_) => "queue_full",
                    mpsc::TrySendError::Disconnected(_) => "writer_disconnected",
                },
                "dropped remote invocation audit record"
            );
        }
    }
}

/// Offloads a security-critical audit record off Tokio async worker threads and awaits durable
/// completion (`sync_data()`) before returning.
pub async fn record_remote_audit_durable_async(data_dir: PathBuf, input: RemoteAuditInput) {
    let surface = input.surface;
    let record = RemoteAuditRecord::from_input(input);
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    let cmd = AuditCommand::AppendAndFlush {
        data_dir: data_dir.clone(),
        record: record.clone(),
        reply: reply_tx,
    };
    let sent_ok = match AuditWriter::global().tx.try_send(cmd) {
        Ok(()) => reply_rx.await.is_ok(),
        Err(_) => false,
    };
    if !sent_ok {
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(err) = RemoteAuditLogger::for_data_dir(&data_dir).append_record(&record) {
                tracing::warn!(
                    target: "goat2_host_kit::remote_audit",
                    ?surface,
                    kind = ?err.kind(),
                    "failed to append durable remote invocation audit record"
                );
            }
        })
        .await;
    }
}

/// Blocks until every previously enqueued background audit record across all data directories has
/// been written and synced to disk.
pub fn flush_remote_audit() {
    let (tx, rx) = mpsc::sync_channel(1);
    if AuditWriter::global()
        .tx
        .send(AuditCommand::Flush {
            data_dir: None,
            reply: tx,
        })
        .is_ok()
    {
        let _ = rx.recv();
    }
}

/// Blocks until every previously enqueued background audit record for `data_dir` has been written
/// and synced to disk.
pub fn flush_remote_audit_for(data_dir: &Path) {
    let (tx, rx) = mpsc::sync_channel(1);
    if AuditWriter::global()
        .tx
        .send(AuditCommand::Flush {
            data_dir: Some(data_dir.to_path_buf()),
            reply: tx,
        })
        .is_ok()
    {
        let _ = rx.recv();
    }
}

fn path_mutex(audit_dir: &Path, file_name: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let registry = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    // Canonicalize the deepest existing ancestor so alias paths (e.g. `/var` vs `/private/var`)
    // serialize on the exact same mutex even before `audit/` exists.
    let key = canonical_lock_key(audit_dir).join(file_name);
    let mut map = registry.lock().unwrap_or_else(|p| p.into_inner());
    Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

fn canonical_lock_key(dir: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(dir) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (dir.parent(), dir.file_name())
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    dir.to_path_buf()
}

fn reject_reparse_point_or_symlink(path: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing symlink in remote audit path: {}", path.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "refusing Windows reparse point in remote audit path: {}",
                    path.display()
                ),
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if meta.uid() != me {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "refusing foreign-owned remote audit path: {}",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

fn reject_unsafe_file_metadata(path: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    reject_reparse_point_or_symlink(path, meta)?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "refusing non-regular file in remote audit path: {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// Ensure `<data_dir>/audit` exists and is an owner-only non-symlink directory (`0o700` on Unix,
/// owner-only DACL on Windows). Refuses symlinks BEFORE calling `private_fs::create_private_dir_all`
/// so `chmod` never follows a planted symlink.
fn ensure_private_audit_dir(dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            reject_reparse_point_or_symlink(dir, &meta)?;
            if !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "remote audit directory path is not a directory: {}",
                        dir.display()
                    ),
                ));
            }
            private_fs::restrict_dir(dir)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => private_fs::create_private_dir_all(dir),
        Err(e) => Err(e),
    }
}

/// Verify an existing active audit file is a non-symlink regular file; if it has wider
/// permissions (e.g. legacy `0o644` or wider Windows DACL), rewrite its bounded contents into a
/// freshly created private file (`0o600` / owner-only DACL) and atomically replace it.
fn ensure_private_or_absent_regular_file(path: &Path, max_file_bytes: u64) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    reject_unsafe_file_metadata(path, &meta)?;

    if private_fs::is_private_as_made(path)? {
        return Ok(());
    }

    // Read existing regular file without following symlinks/reparse points, bounded to max_file_bytes.
    let mut existing = open_readonly_nofollow(path)?;
    let opened_meta = existing.metadata()?;
    reject_unsafe_file_metadata(path, &opened_meta)?;
    let mut buf = Vec::new();
    std::io::Read::by_ref(&mut existing)
        .take(max_file_bytes)
        .read_to_end(&mut buf)?;
    drop(existing);

    let tmp = path.with_extension(format!("jsonl.private.{}.tmp", std::process::id()));
    remove_if_exists_checked(&tmp)?;
    let write_res = private_fs::create_private_file(&tmp).and_then(|mut file| {
        if !buf.is_empty() {
            file.write_all(&buf)?;
        }
        file.sync_data()?;
        drop(file);
        std::fs::rename(&tmp, path)
    });
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

fn open_readonly_nofollow(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        OpenOptions::new().read(true).open(path)
    }
}

fn remove_if_exists_checked(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            reject_unsafe_file_metadata(path, &meta)?;
            std::fs::remove_file(path)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Rotate `remote-calls.jsonl` atomically while holding the per-path mutex:
/// - Keeps at most `max_files` files total (`remote-calls.jsonl` + `.1`..`.<max_files - 1>`).
/// - Refuses symlinks/reparse points in any generation slot before touching them.
/// - Creates the new active file via `private_fs::create_private_file` (`0o600` from byte 0).
fn rotate_locked(active_path: &Path, max_files: usize) -> io::Result<()> {
    let max_rotated = max_files.saturating_sub(1);
    if max_rotated == 0 {
        remove_if_exists_checked(active_path)?;
        let _ = private_fs::create_private_file(active_path)?;
        return Ok(());
    }

    // Validate all existing rotated slots before shifting.
    for slot_idx in 1..=max_rotated {
        let slot = remote_audit_rotated_path(active_path, slot_idx);
        match std::fs::symlink_metadata(&slot) {
            Ok(meta) => reject_unsafe_file_metadata(&slot, &meta)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }

    let oldest = remote_audit_rotated_path(active_path, max_rotated);
    remove_if_exists_checked(&oldest)?;

    for slot_idx in (1..max_rotated).rev() {
        let src = remote_audit_rotated_path(active_path, slot_idx);
        let dst = remote_audit_rotated_path(active_path, slot_idx + 1);
        match std::fs::symlink_metadata(&src) {
            Ok(meta) => {
                reject_unsafe_file_metadata(&src, &meta)?;
                std::fs::rename(&src, &dst)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }

    let first_rotated = remote_audit_rotated_path(active_path, 1);
    std::fs::rename(active_path, &first_rotated)?;
    let _fresh = private_fs::create_private_file(active_path)?;
    Ok(())
}

#[cfg(test)]
#[path = "remote_audit_tests.rs"]
mod tests;
