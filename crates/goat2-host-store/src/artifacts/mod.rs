//! The private local artifact store (GOAT Artifacts P1-A): bounded UTF-8 text artifacts with
//! immutable, content-addressed versions under `<dataDir>/artifacts/`.
//!
//! Contract, write protocol, quotas and recovery: `docs/design/artifacts-p1a.md`. Short form:
//!
//! - metadata in a hardened `0o600` WAL SQLite (`artifacts.sqlite`), text in zstd blob files named
//!   by the SHA-256 of the raw text (`blobs/sha256/<ab>/<cd>/<sha>.zst`), deduplicated;
//! - a write reserves quota with a `pending_blob_writes` intent (transaction A), writes and
//!   publishes the blob, then commits the version and drops the intent (transaction B); an abort or
//!   a crash in between is cleaned up by the abort path or by startup recovery;
//! - quotas are logical (compressed stored blob bytes plus reservations) and derived from rows inside
//!   the transaction that changes them.
//!
//! The host opens this by default, with an opt-out switch; UI commands and `artifact.*` tools
//! reach it through the host boundary.

mod blobs;
#[cfg(test)]
mod crash_tests;
mod diff;
mod disk;
#[cfg(test)]
mod gc_tests;
pub mod kv;
#[cfg(test)]
mod list_delete_tests;
mod recovery;
mod sqlite;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use goat2_contracts::{
    ARTIFACT_BLOB_GC_GRACE_MS, ARTIFACT_HARD_STORED_BYTES, ARTIFACT_MAX_ARTIFACTS,
    ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN, ARTIFACT_MAX_CONCURRENT_READS,
    ARTIFACT_MAX_CONCURRENT_WRITES, ARTIFACT_MAX_DECODE_BYTES, ARTIFACT_MAX_PINNED_VERSIONS,
    ARTIFACT_MAX_REQUEST_ENTRIES, ARTIFACT_MAX_ROLLING_VERSIONS, ARTIFACT_MAX_TEXT_BYTES,
    ARTIFACT_MAX_TITLE_CHARS, ARTIFACT_MIN_FREE_DISK_BYTES, ARTIFACT_REQUEST_RETENTION_MS,
    ARTIFACT_SCHEMA_VERSION, ARTIFACT_SOFT_STORED_BYTES, ArtifactCapabilities, ArtifactChange,
    ArtifactDetailValue, ArtifactErrorCode, ArtifactId, ArtifactKind, ArtifactListValue,
    ArtifactOrigin, ArtifactRecord, ArtifactStatus, ArtifactTextValue, ArtifactVersionId,
    ArtifactVersionRecord, ArtifactWriteValue, ThreadId,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use recovery::RecoveryReport;
pub use sqlite::MaintenanceReport;

use sqlite::sql;

type Code = ArtifactErrorCode;

/// The store's directory under a data dir.
pub const ARTIFACTS_DIR: &str = "artifacts";
const LOCK_FILE: &str = "store.lock";
/// Default [ArtifactStoreConfig::lock_wait].
pub const DEFAULT_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// Poll interval while waiting for `store.lock`.
const LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(20);
/// Writes between automatic WAL maintenance passes.
const MAINTENANCE_INTERVAL: u64 = 64;
/// Longest host id, caller scope, project id or thread id.
const MAX_SCOPE_LEN: usize = 256;
/// Default and largest [ListArtifacts::limit].
pub const LIST_DEFAULT_LIMIT: u32 = 50;
pub const LIST_MAX_LIMIT: u32 = 100;

/// A value-free store error: a stable code and a fixed description (never artifact text, titles or
/// content paths).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("artifact store: {} ({detail})", code.as_str())]
pub struct ArtifactStoreError {
    pub code: ArtifactErrorCode,
    pub detail: &'static str,
}

impl ArtifactStoreError {
    pub fn new(code: ArtifactErrorCode, detail: &'static str) -> Self {
        Self { code, detail }
    }
}

fn err(code: Code, detail: &'static str) -> ArtifactStoreError {
    ArtifactStoreError::new(code, detail)
}

fn io_err(detail: &'static str) -> impl Fn(std::io::Error) -> ArtifactStoreError {
    move |_| err(Code::IoError, detail)
}

/// The store's limits. [Default] is the P1-A contract (design section 6); tests lower them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactLimits {
    pub max_text_bytes: u64,
    pub max_decode_bytes: u64,
    pub max_artifacts: u64,
    pub max_rolling_versions: u32,
    pub max_pinned_versions: u32,
    pub soft_stored_bytes: u64,
    pub hard_stored_bytes: u64,
    pub min_free_disk_bytes: u64,
    pub max_concurrent_writes: u32,
    pub max_concurrent_reads: u32,
    pub request_retention_ms: u64,
    pub max_request_entries: u64,
    /// How long a blob no version names stays before GC may unlink it (P1-C).
    pub blob_gc_grace_ms: u64,
}

impl Default for ArtifactLimits {
    fn default() -> Self {
        Self {
            max_text_bytes: ARTIFACT_MAX_TEXT_BYTES,
            max_decode_bytes: ARTIFACT_MAX_DECODE_BYTES,
            max_artifacts: ARTIFACT_MAX_ARTIFACTS,
            max_rolling_versions: ARTIFACT_MAX_ROLLING_VERSIONS,
            max_pinned_versions: ARTIFACT_MAX_PINNED_VERSIONS,
            soft_stored_bytes: ARTIFACT_SOFT_STORED_BYTES,
            hard_stored_bytes: ARTIFACT_HARD_STORED_BYTES,
            min_free_disk_bytes: ARTIFACT_MIN_FREE_DISK_BYTES,
            max_concurrent_writes: ARTIFACT_MAX_CONCURRENT_WRITES,
            max_concurrent_reads: ARTIFACT_MAX_CONCURRENT_READS,
            request_retention_ms: ARTIFACT_REQUEST_RETENTION_MS,
            max_request_entries: ARTIFACT_MAX_REQUEST_ENTRIES,
            blob_gc_grace_ms: ARTIFACT_BLOB_GC_GRACE_MS,
        }
    }
}

/// Milliseconds since the Unix epoch.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    })
}

/// How to open a store.
#[derive(Clone)]
pub struct ArtifactStoreConfig {
    /// The data dir; the store lives in `<data_dir>/artifacts/`.
    pub data_dir: PathBuf,
    /// This host's id: the `hostId` of local requests in the idempotency ledger.
    pub host_id: String,
    pub limits: ArtifactLimits,
    pub clock: Clock,
    /// How long [ArtifactStore::open] waits for `store.lock` before it answers `locked`. A child
    /// process this one just spawned holds a copy of the lock's descriptor until it execs (it is
    /// close-on-exec), and a host restart can overlap the old process's exit; both release it
    /// within moments, while another live owner keeps it for the whole wait.
    pub lock_wait: std::time::Duration,
    /// `window.goat.storage` limits (P1-C). Their free-space floor is taken from [Self::limits].
    pub kv_limits: kv::KvLimits,
    #[cfg(test)]
    pub(crate) fail: Option<FailHook>,
}

impl ArtifactStoreConfig {
    pub fn new(data_dir: impl Into<PathBuf>, host_id: impl Into<String>) -> Self {
        Self {
            data_dir: data_dir.into(),
            host_id: host_id.into(),
            limits: ArtifactLimits::default(),
            clock: system_clock(),
            lock_wait: DEFAULT_LOCK_WAIT,
            kv_limits: kv::KvLimits::default(),
            #[cfg(test)]
            fail: None,
        }
    }
}

/// Points in the write and recovery protocol where tests stop the store (crash tests).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailPoint {
    /// After transaction A committed, before the tmp file.
    BeforeTmp,
    /// After the tmp file is written and synced, before publication.
    BeforeRename,
    /// After publication and the durable handoff, before transaction B.
    AfterRename,
    /// After transaction B committed, before GC.
    AfterCommit,
    /// Abort path: an unlink of the writer's files.
    AbortUnlink,
    /// GC: the unlink of an unreferenced blob.
    GcUnlink,
    /// GC: after that unlink, before the row is dropped.
    GcAfterUnlink,
    /// Recovery, releasing an intent: before its final file is unlinked.
    RecoveryBeforeUnlink,
    /// Recovery, releasing an intent: after the unlink, before its transaction commits.
    RecoveryAfterUnlink,
    /// Recovery, scanning a store directory: one entry (an injected read error fails the open).
    RecoveryScanEntry,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailAction {
    Continue,
    /// Stop right here, as if the process died: no abort path, no cleanup.
    Crash,
    /// End the process (`std::process::exit(77)`), for child-process crash tests.
    Exit,
    /// Make the file operation at this point fail (unlink fail points only).
    FailIo,
}

#[cfg(test)]
pub(crate) type FailHook = Arc<dyn Fn(FailPoint) -> FailAction + Send + Sync>;

/// Internal outcome: a store error, or a simulated crash that skips every cleanup.
#[derive(Debug)]
enum Stop {
    Err(ArtifactStoreError),
    #[cfg(test)]
    Crash,
}

impl From<ArtifactStoreError> for Stop {
    fn from(e: ArtifactStoreError) -> Self {
        Stop::Err(e)
    }
}

impl From<Stop> for ArtifactStoreError {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Err(e) => e,
            #[cfg(test)]
            Stop::Crash => err(Code::IoError, "simulated crash"),
        }
    }
}

/// Identity of a request for idempotent retries (design section 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestKey {
    /// The requesting host (local calls pass the store's host id).
    pub host_id: String,
    /// The caller: a thread id, `owner`, ...
    pub caller_scope: String,
    /// 1..=128 characters of `[A-Za-z0-9._:-]`.
    pub client_request_id: String,
}

/// A new artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateArtifact {
    pub request: Option<RequestKey>,
    pub title: String,
    pub kind: ArtifactKind,
    pub project_id: Option<String>,
    /// `project_id` was taken from the calling thread, not named by the call (ART-UX): the request
    /// ledger hashes the call's own arguments (no project), so a retry replays its first answer even
    /// after the thread moved to another project, and a key recorded before the default still replays.
    pub project_from_thread: bool,
    pub thread_id: Option<ThreadId>,
    /// Where the text came from (`local` for text written by the caller).
    pub origin: ArtifactOrigin,
    /// What it may do when it runs (P1-C: only storage can be declared yet).
    pub capabilities: ArtifactCapabilities,
    pub text: String,
}

/// How an update changes the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactEdit {
    /// Replace the single exact occurrence of `old_text`; none or several fail with 0 bytes written.
    Patch { old_text: String, new_text: String },
    /// Replace the whole text.
    Replace { text: String },
    /// Copy an existing version into a new version without rewriting history.
    Restore { version: u32 },
}

/// A new version of an existing artifact, made from `expected_version`, which must be the latest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateArtifact {
    pub request: Option<RequestKey>,
    pub artifact_id: ArtifactId,
    pub expected_version: u32,
    pub edit: ArtifactEdit,
}

/// The result of a committed (or replayed) write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteOutcome {
    pub artifact: ArtifactRecord,
    pub version: ArtifactVersionRecord,
    /// True when this is the stored result of an earlier request with the same key and payload.
    #[serde(skip)]
    pub replayed: bool,
}

/// One version's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactContent {
    pub artifact: ArtifactRecord,
    pub version: ArtifactVersionRecord,
    pub text: String,
}

impl From<ArtifactContent> for ArtifactTextValue {
    fn from(c: ArtifactContent) -> Self {
        Self {
            artifact: c.artifact,
            version: c.version,
            text: c.text,
        }
    }
}

impl From<WriteOutcome> for ArtifactWriteValue {
    fn from(o: WriteOutcome) -> Self {
        Self {
            artifact: o.artifact,
            version: o.version,
            replayed: o.replayed,
        }
    }
}

impl From<ArtifactPage> for ArtifactListValue {
    fn from(p: ArtifactPage) -> Self {
        Self {
            artifacts: p.artifacts,
            next_cursor: p.next_cursor,
        }
    }
}

/// Why [ArtifactStore::with_kv] refused before touching storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KvRefusal {
    /// The artifact is gone.
    NotFound,
    /// The artifact does not declare storage.
    NotGranted,
    /// The frame's version is gone, or the caller's handle stopped being valid.
    Stale,
    /// Too many reads at once.
    Busy,
    Internal,
}

/// Which artifacts [ArtifactStore::list] returns: newest first (`createdAtMs`, then id), filtered by
/// every field that is set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListArtifacts {
    pub thread_id: Option<ThreadId>,
    pub project_id: Option<String>,
    pub kind: Option<ArtifactKind>,
    /// 1..=[LIST_MAX_LIMIT]; `None` is [LIST_DEFAULT_LIMIT].
    pub limit: Option<u32>,
    /// The `next_cursor` of the previous page.
    pub cursor: Option<String>,
}

/// One page of [ArtifactStore::list].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactPage {
    pub artifacts: Vec<ArtifactRecord>,
    /// Pass as [ListArtifacts::cursor] for the next page; `None` on the last page.
    pub next_cursor: Option<String>,
}

/// Removes an artifact and every version it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteArtifact {
    /// Idempotency key (design section 7, `opKind` `delete`): a retry after a lost answer replays
    /// the first answer even though the artifact is gone.
    pub request: Option<RequestKey>,
    pub artifact_id: ArtifactId,
    /// When set, the delete is refused (`version_conflict`) unless this is still the latest version.
    pub expected_version: Option<u32>,
}

/// The result of a committed (or replayed) delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteOutcome {
    /// The artifact as it was when it was deleted.
    pub artifact: ArtifactRecord,
    /// True when this is the stored answer of an earlier request with the same key and payload.
    pub replayed: bool,
}

/// Logical quota usage (design section 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtifactUsage {
    pub artifacts: u64,
    /// Compressed bytes of every blob row (deduplicated, including rows awaiting unlink).
    pub committed_bytes: u64,
    /// Bytes reserved by in-flight and aborted intents.
    pub reserved_bytes: u64,
    /// `committed_bytes + reserved_bytes`: what the hard cap is checked against.
    pub stored_bytes: u64,
    pub soft_limit_exceeded: bool,
}

/// In-process concurrency permits (8 writes / 16 reads): over the limit is `busy` at once.
struct Permits {
    used: AtomicU32,
    max: u32,
}

struct Permit<'a>(&'a Permits);

impl Permits {
    fn new(max: u32) -> Self {
        Self {
            used: AtomicU32::new(0),
            max,
        }
    }

    fn try_acquire(&self) -> Result<Permit<'_>, ArtifactStoreError> {
        self.used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.max).then_some(n + 1)
            })
            .map(|_| Permit(self))
            .map_err(|_| err(Code::Busy, "too many concurrent artifact operations"))
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Ordering::AcqRel);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct Inner {
    root: PathBuf,
    db_path: PathBuf,
    host_id: String,
    limits: ArtifactLimits,
    clock: Clock,
    /// Lock order (design section 5): blob gate -> publish lock -> writer connection.
    gate: RwLock<()>,
    publish: Mutex<()>,
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
    writes: Permits,
    reads: Permits,
    writes_since_maintenance: AtomicU64,
    /// Per-artifact `window.goat.storage` files under `kv/` (P1-C).
    kv: kv::ArtifactKv,
    /// Storage calls hold it shared while they check the artifact and run; a delete holds it
    /// exclusively while it removes the artifact and its file, so no call recreates a deleted
    /// artifact's file. Taken before the blob gate, never while holding it.
    kv_gate: RwLock<()>,
    /// Deletes that asked for the KV gate (a test proves a delete is queued behind a storage call).
    #[cfg(test)]
    kv_gate_waiters: AtomicU32,
    /// Held for the store's life: one process owns the store.
    _lock: File,
    #[cfg(test)]
    fail: Option<FailHook>,
}

/// The artifact store. Cheap to clone; every clone shares one store.
#[derive(Clone)]
pub struct ArtifactStore {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ArtifactStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArtifactStore")
            .field("root", &self.inner.root)
            .finish_non_exhaustive()
    }
}

/// A reader connection borrowed from the pool and returned on drop.
struct Reader<'a> {
    store: &'a Inner,
    conn: Option<Connection>,
}

impl std::ops::Deref for Reader<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("reader connection")
    }
}

impl std::ops::DerefMut for Reader<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("reader connection")
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            lock(&self.store.readers).push(conn);
        }
    }
}

/// The text of a write, hashed and compressed in memory before anything touches the disk.
struct Prepared {
    sha: String,
    raw_bytes: u64,
    compressed: Vec<u8>,
}

impl Prepared {
    fn new(text: &str) -> Result<Self, ArtifactStoreError> {
        Ok(Self {
            sha: sha256_hex(text.as_bytes()),
            raw_bytes: text.len() as u64,
            compressed: blobs::compress(text.as_bytes())
                .map_err(io_err("could not compress artifact text"))?,
        })
    }
}

/// What a write makes.
enum Target {
    Create {
        artifact_id: ArtifactId,
        title: String,
        kind: ArtifactKind,
        project_id: Option<String>,
        thread_id: Option<ThreadId>,
        origin: ArtifactOrigin,
        capabilities: ArtifactCapabilities,
    },
    Update {
        artifact_id: ArtifactId,
        expected_version: u32,
        change: ArtifactChange,
    },
}

struct LedgerKey {
    host_id: String,
    caller_scope: String,
    op_kind: &'static str,
    client_request_id: String,
}

struct Plan {
    key: Option<LedgerKey>,
    payload_sha256: String,
    target: Target,
    prepared: Prepared,
}

/// A ledger hit: replay or conflict (design section 7).
type LedgerHit = Result<WriteOutcome, ArtifactStoreError>;

/// Transaction B's result.
enum Committed {
    Done(WriteOutcome, bool),
    Ledger(LedgerHit),
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn new_hex_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn valid_scope(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_SCOPE_LEN && !value.chars().any(char::is_control)
}

fn validate_key(key: &RequestKey) -> Result<(), ArtifactStoreError> {
    let id = &key.client_request_id;
    let id_ok = !id.is_empty()
        && id.len() <= ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
    if !id_ok || !valid_scope(&key.host_id) || !valid_scope(&key.caller_scope) {
        return Err(err(Code::InvalidRequest, "invalid request key"));
    }
    Ok(())
}

fn validate_title(title: &str) -> Result<String, ArtifactStoreError> {
    let trimmed = title.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > ARTIFACT_MAX_TITLE_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(err(Code::InvalidRequest, "invalid artifact title"));
    }
    Ok(trimmed.to_owned())
}

fn ledger_key(request: &Option<RequestKey>, op_kind: &'static str) -> Option<LedgerKey> {
    request.as_ref().map(|k| LedgerKey {
        host_id: k.host_id.clone(),
        caller_scope: k.caller_scope.clone(),
        op_kind,
        client_request_id: k.client_request_id.clone(),
    })
}

/// Canonical payload hash: a fixed-order JSON object of every input field, texts by their hash.
fn payload_hash(value: &serde_json::Value) -> String {
    sha256_hex(value.to_string().as_bytes())
}

fn create_payload(req: &CreateArtifact, title: &str) -> String {
    let mut fields = serde_json::json!([
        "create",
        title,
        req.kind.as_str(),
        if req.project_from_thread {
            None
        } else {
            req.project_id.as_deref()
        },
        req.thread_id.as_ref().map(ThreadId::as_str),
        sha256_hex(req.text.as_bytes()),
    ]);
    // Schema 2 added the origin; a local create keeps the P1-A encoding, so a key recorded before
    // the upgrade still replays.
    if req.origin != ArtifactOrigin::Local
        && let Some(list) = fields.as_array_mut()
    {
        list.push(serde_json::json!(req.origin.as_str()));
    }
    // P1-C: declared capabilities join the hash only when some are on, so earlier keys still replay.
    if req.capabilities != ArtifactCapabilities::default()
        && let Some(list) = fields.as_array_mut()
    {
        list.push(serde_json::json!(["capabilities", req.capabilities]));
    }
    payload_hash(&fields)
}

/// A promote's ledger payload: the hash of its own arguments, never of the file text.
fn promote_payload(args_sha256: &str) -> String {
    payload_hash(&serde_json::json!(["promote", args_sha256]))
}

fn update_payload(req: &UpdateArtifact) -> String {
    let edit = match &req.edit {
        ArtifactEdit::Patch { old_text, new_text } => serde_json::json!([
            "patch",
            sha256_hex(old_text.as_bytes()),
            sha256_hex(new_text.as_bytes())
        ]),
        ArtifactEdit::Replace { text } => {
            serde_json::json!(["replace", sha256_hex(text.as_bytes())])
        }
        ArtifactEdit::Restore { version } => serde_json::json!(["restore", version]),
    };
    payload_hash(&serde_json::json!([
        "update",
        req.artifact_id.as_str(),
        req.expected_version,
        edit
    ]))
}

impl ArtifactStore {
    /// Opens (creating when missing) the store in `<data_dir>/artifacts/` and runs startup recovery.
    pub fn open(config: ArtifactStoreConfig) -> Result<(Self, RecoveryReport), ArtifactStoreError> {
        if !valid_scope(&config.host_id) {
            return Err(err(Code::InvalidRequest, "invalid host id"));
        }
        // SQLite's no-follow open refuses a symlink anywhere in the path, and ordinary data dirs
        // can sit below one (macOS /var -> /private/var, a symlinked home): resolve the data dir
        // once. The store's own directories, database and sidecars stay under the no-symlink
        // checks below.
        let data_dir = std::fs::canonicalize(&config.data_dir)
            .map_err(io_err("could not resolve the data dir"))?;
        let root = data_dir.join(ARTIFACTS_DIR);
        // Durable store directories before anything can commit (design section 5, recovery).
        for dir in [
            root.clone(),
            blobs::blobs_dir(&root),
            blobs::tmp_dir(&root),
            blobs::sha_dir(&root),
        ] {
            blobs::ensure_dir_durable(&dir)
                .map_err(io_err("could not create the artifact store directories"))?;
        }
        let lock_file = open_lock_file(&root.join(LOCK_FILE))?;
        lock_store(&lock_file, config.lock_wait)?;
        let db_path = root.join(sqlite::DB_FILE);
        let mut writer = sqlite::open_raw(&db_path, true)?;
        if sqlite::user_version(&writer)? > ARTIFACT_SCHEMA_VERSION {
            return Err(err(
                Code::SchemaTooNew,
                "the artifact database is from a newer build",
            ));
        }
        sqlite::configure_auto_vacuum(&writer)?;
        sqlite::configure(&writer)?;
        sqlite::migrate(&mut writer)?;
        sqlite::harden_files(&db_path)?;
        // Every directory entry on the store's path is durable before anything commits, also
        // when an earlier open created a directory and died before syncing it.
        for dir in [
            data_dir.as_path(),
            root.as_path(),
            blobs::blobs_dir(&root).as_path(),
        ] {
            blobs::sync_dir(dir)
                .map_err(io_err("could not sync the artifact store directories"))?;
        }
        let limits = config.limits;
        let kv = kv::ArtifactKv::new(
            root.join(kv::KV_DIR),
            kv::KvLimits {
                min_free_disk_bytes: limits.min_free_disk_bytes,
                ..config.kv_limits
            },
            config.clock.clone(),
        );
        let store = Self {
            inner: Arc::new(Inner {
                root,
                db_path,
                host_id: config.host_id,
                writes: Permits::new(limits.max_concurrent_writes),
                reads: Permits::new(limits.max_concurrent_reads),
                limits,
                clock: config.clock,
                gate: RwLock::new(()),
                publish: Mutex::new(()),
                writer: Mutex::new(writer),
                readers: Mutex::new(Vec::new()),
                writes_since_maintenance: AtomicU64::new(0),
                kv,
                kv_gate: RwLock::new(()),
                #[cfg(test)]
                kv_gate_waiters: AtomicU32::new(0),
                _lock: lock_file,
                #[cfg(test)]
                fail: config.fail,
            }),
        };
        let report = recovery::recover(&store).map_err(ArtifactStoreError::from)?;
        store.maintain();
        Ok((store, report))
    }

    /// The store's directory.
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// The `window.goat.storage` files of this store's artifacts (P1-C), for tests and recovery.
    /// Bridge calls go through [Self::with_kv].
    pub fn kv(&self) -> &kv::ArtifactKv {
        &self.inner.kv
    }

    /// Runs one `window.goat.storage` operation for a frame of `version_id` (P1-C). Under the KV
    /// gate (a delete holds it exclusively while it removes the artifact and its file) it checks,
    /// right before `op`: the artifact still exists, still declares storage and still keeps that
    /// version, and `still_valid` (the caller's handle checks: owner alive, frame generation
    /// current) holds. Nothing it refuses has touched the file.
    pub fn with_kv<T>(
        &self,
        artifact_id: &ArtifactId,
        version_id: &ArtifactVersionId,
        still_valid: impl Fn() -> bool,
        op: impl FnOnce(&kv::ArtifactKv, &dyn Fn() -> bool) -> Result<T, kv::KvError>,
    ) -> Result<Result<T, kv::KvError>, KvRefusal> {
        let _gate = self.inner.kv_gate.read().unwrap_or_else(|p| p.into_inner());
        {
            let _permit = self
                .inner
                .reads
                .try_acquire()
                .map_err(|_| KvRefusal::Busy)?;
            let conn = self.reader().map_err(|_| KvRefusal::Internal)?;
            let record = load_artifact(&conn, artifact_id)
                .map_err(|_| KvRefusal::Internal)?
                .ok_or(KvRefusal::NotFound)?;
            if !record.capabilities.storage {
                return Err(KvRefusal::NotGranted);
            }
            let kept: bool = conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM artifact_versions WHERE artifact_id = ?1 AND version_id = ?2)",
                    params![artifact_id.as_str(), version_id.as_str()],
                    |r| r.get(0),
                )
                .map_err(|_| KvRefusal::Internal)?;
            if !kept {
                return Err(KvRefusal::Stale);
            }
        }
        if !still_valid() {
            return Err(KvRefusal::Stale);
        }
        // The KV writer asks again once it holds its lock (`set_guarded` / `delete_guarded`).
        Ok(op(&self.inner.kv, &still_valid))
    }

    /// This host's id (the `hostId` of local requests).
    pub fn host_id(&self) -> &str {
        &self.inner.host_id
    }

    pub fn limits(&self) -> &ArtifactLimits {
        &self.inner.limits
    }

    fn now(&self) -> u64 {
        (self.inner.clock)()
    }

    #[cfg(test)]
    fn fail(&self, point: FailPoint) -> Result<(), Stop> {
        match self
            .inner
            .fail
            .as_ref()
            .map_or(FailAction::Continue, |f| f(point))
        {
            FailAction::Continue => Ok(()),
            FailAction::Crash => Err(Stop::Crash),
            FailAction::Exit => std::process::exit(77),
            FailAction::FailIo => Err(Stop::Err(err(Code::IoError, "injected I/O failure"))),
        }
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn fail(&self, _point: FailPoint) -> Result<(), Stop> {
        Ok(())
    }

    fn reader(&self) -> Result<Reader<'_>, ArtifactStoreError> {
        let pooled = lock(&self.inner.readers).pop();
        let conn = match pooled {
            Some(conn) => conn,
            None => {
                let conn = sqlite::open_raw(&self.inner.db_path, false)?;
                sqlite::configure(&conn)?;
                conn
            }
        };
        Ok(Reader {
            store: &self.inner,
            conn: Some(conn),
        })
    }

    fn writer(&self) -> MutexGuard<'_, Connection> {
        lock(&self.inner.writer)
    }

    // ---------- reads ----------

    /// An artifact's metadata.
    pub fn get(&self, artifact_id: &ArtifactId) -> Result<ArtifactRecord, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let conn = self.reader()?;
        load_artifact(&conn, artifact_id)?.ok_or_else(|| err(Code::NotFound, "artifact not found"))
    }

    /// An artifact's kept versions, oldest first.
    pub fn versions(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<Vec<ArtifactVersionRecord>, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let conn = self.reader()?;
        if load_artifact(&conn, artifact_id)?.is_none() {
            return Err(err(Code::NotFound, "artifact not found"));
        }
        load_versions(&conn, artifact_id)
    }

    /// The text of one version (`None`: the latest).
    pub fn read(
        &self,
        artifact_id: &ArtifactId,
        version: Option<u32>,
    ) -> Result<ArtifactContent, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let (artifact, version, compressed) = self.read_snapshot(artifact_id, version)?;
        let text = decode_text(&self.inner.limits, &version, &compressed)?;
        Ok(ArtifactContent {
            artifact,
            version,
            text,
        })
    }

    /// Looks up the artifact and version and reads the compressed blob, under the shared blob gate
    /// and one read snapshot; the file is closed before the gate is released.
    fn read_snapshot(
        &self,
        artifact_id: &ArtifactId,
        version: Option<u32>,
    ) -> Result<(ArtifactRecord, ArtifactVersionRecord, Vec<u8>), ArtifactStoreError> {
        let _gate = self.inner.gate.read().unwrap_or_else(|p| p.into_inner());
        let mut conn = self.reader()?;
        let tx = conn.transaction().map_err(sql)?;
        let artifact = load_artifact(&tx, artifact_id)?
            .ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
        let number = version.unwrap_or(artifact.latest_version);
        let version = load_version(&tx, artifact_id, number)?
            .ok_or_else(|| err(Code::NotFound, "artifact version not found"))?;
        let compressed = self.read_blob_bytes(&version)?;
        tx.finish().map_err(sql)?;
        Ok((artifact, version, compressed))
    }

    fn read_blob_bytes(
        &self,
        version: &ArtifactVersionRecord,
    ) -> Result<Vec<u8>, ArtifactStoreError> {
        blobs::read_blob(
            &self.inner.root,
            &version.content_sha256,
            version.stored_bytes,
        )
        .map_err(|_| err(Code::Corrupt, "artifact blob is missing or damaged"))
    }

    /// Logical quota usage.
    pub fn usage(&self) -> Result<ArtifactUsage, ArtifactStoreError> {
        let conn = self.reader()?;
        usage_of(&conn, &self.inner.limits)
    }

    /// One page of artifacts, newest first (`createdAtMs`, then id), filtered by every set field
    /// of `query`. The cursor names the last artifact of the previous page, so a page never
    /// repeats or skips an artifact that existed on both pages.
    pub fn list(&self, query: &ListArtifacts) -> Result<ArtifactPage, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let limit = query.limit.unwrap_or(LIST_DEFAULT_LIMIT);
        if limit == 0
            || limit > LIST_MAX_LIMIT
            || query.project_id.as_deref().is_some_and(|p| !valid_scope(p))
            || query
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_scope(t.as_str()))
            || query.kind.as_ref().is_some_and(|k| !k.is_known())
        {
            return Err(err(Code::InvalidRequest, "invalid artifact list query"));
        }
        let after = query.cursor.as_deref().map(decode_cursor).transpose()?;
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {ARTIFACT_COLUMNS} FROM artifacts WHERE (?1 IS NULL OR thread_id = ?1) AND (?2 IS NULL OR project_id = ?2) AND (?3 IS NULL OR kind = ?3) AND (?4 IS NULL OR created_at_ms < ?4 OR (created_at_ms = ?4 AND artifact_id < ?5)) ORDER BY created_at_ms DESC, artifact_id DESC LIMIT ?6"
            ))
            .map_err(sql)?;
        let rows: Vec<(ArtifactRecord, String)> = stmt
            .query_map(
                params![
                    query.thread_id.as_ref().map(ThreadId::as_str),
                    query.project_id,
                    query.kind.as_ref().map(ArtifactKind::as_str),
                    after.as_ref().map(|(ms, _)| to_i64(*ms)),
                    after.as_ref().map(|(_, id)| id.as_str()),
                    i64::from(limit) + 1,
                ],
                row_to_artifact,
            )
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?;
        let mut artifacts = rows
            .into_iter()
            .map(with_capabilities)
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = if artifacts.len() > limit as usize {
            artifacts.truncate(limit as usize);
            artifacts.last().map(encode_cursor)
        } else {
            None
        };
        Ok(ArtifactPage {
            artifacts,
            next_cursor,
        })
    }

    // ---------- writes ----------

    /// Creates an artifact with its first version.
    pub fn create(&self, req: CreateArtifact) -> Result<WriteOutcome, ArtifactStoreError> {
        self.create_keyed(req, None)
    }

    /// The answer an earlier `artifact.promote` with this key committed (`opKind` `promote`), looked
    /// up before the caller reads its source file: `Some` replays it, `idempotency_conflict` when the
    /// key was used with other arguments, `None` when the key is unused (or expired).
    /// `args_sha256` is a hash of the promote call's own arguments (path, title, kind, project), so
    /// a retry replays even after the file changed or went away.
    pub fn promote_replay(
        &self,
        key: &RequestKey,
        args_sha256: &str,
    ) -> Result<Option<WriteOutcome>, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        validate_key(key)?;
        let key = ledger_key(&Some(key.clone()), "promote").expect("a key");
        let payload_sha256 = promote_payload(args_sha256);
        let hit = {
            let conn = self.reader()?;
            ledger_lookup(&conn, &key, &payload_sha256, self.now(), &self.inner.limits)?
        };
        hit.map(|hit| self.finish_replay(&key, hit)).transpose()
    }

    /// Creates the artifact a promote made, keyed by the promote's arguments (see
    /// [ArtifactStore::promote_replay]): the ledger row commits with the version, and a duplicate
    /// racing this one replays instead of writing a second artifact.
    pub fn create_promoted(
        &self,
        req: CreateArtifact,
        args_sha256: &str,
    ) -> Result<WriteOutcome, ArtifactStoreError> {
        if req.request.is_none() {
            return Err(err(Code::InvalidRequest, "a promote needs a request key"));
        }
        self.create_keyed(req, Some(promote_payload(args_sha256)))
    }

    /// [ArtifactStore::create] with the ledger `opKind` `create` and the payload of its fields, or
    /// `promote` with `promote_payload`.
    fn create_keyed(
        &self,
        req: CreateArtifact,
        promote_payload: Option<String>,
    ) -> Result<WriteOutcome, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        let title = validate_title(&req.title)?;
        if let Some(key) = &req.request {
            validate_key(key)?;
        }
        if req.project_id.as_deref().is_some_and(|p| !valid_scope(p))
            || req
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_scope(t.as_str()))
            || !req.kind.is_known()
            || !req.origin.is_known()
        {
            return Err(err(Code::InvalidRequest, "invalid artifact fields"));
        }
        // P1-C serves the storage bridge only; the other bridges are not built yet.
        let caps = req.capabilities;
        if caps.ai || caps.offline_snapshot || caps.share {
            return Err(err(
                Code::InvalidRequest,
                "only the storage capability can be declared",
            ));
        }
        self.check_text(&req.text)?;
        let (key, payload_sha256) = match promote_payload {
            Some(payload) => (ledger_key(&req.request, "promote"), payload),
            None => (
                ledger_key(&req.request, "create"),
                create_payload(&req, &title),
            ),
        };
        if let Some(key) = &key {
            let conn = self.reader()?;
            if let Some(hit) =
                ledger_lookup(&conn, key, &payload_sha256, self.now(), &self.inner.limits)?
            {
                drop(conn);
                return self.finish_replay(key, hit);
            }
        }
        let prepared = Prepared::new(&req.text)?;
        let plan = Plan {
            key,
            payload_sha256,
            target: Target::Create {
                artifact_id: ArtifactId::new(format!("{}{}", ArtifactId::PREFIX, new_hex_id())),
                title,
                kind: req.kind,
                project_id: req.project_id,
                thread_id: req.thread_id,
                origin: req.origin,
                capabilities: req.capabilities,
            },
            prepared,
        };
        self.commit_write(plan).map_err(ArtifactStoreError::from)
    }

    /// Adds a version to an artifact, made from `expected_version`.
    pub fn update(&self, req: UpdateArtifact) -> Result<WriteOutcome, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        if let Some(key) = &req.request {
            validate_key(key)?;
        }
        if !req.artifact_id.is_well_formed() || req.expected_version == 0 {
            return Err(err(Code::InvalidRequest, "invalid artifact update"));
        }
        match &req.edit {
            ArtifactEdit::Patch { old_text, new_text } => {
                if old_text.is_empty() {
                    return Err(err(Code::InvalidRequest, "patch text is empty"));
                }
                self.check_text(old_text)?;
                self.check_text(new_text)?;
            }
            ArtifactEdit::Replace { text } => self.check_text(text)?,
            ArtifactEdit::Restore { version } if *version == 0 => {
                return Err(err(Code::InvalidRequest, "invalid restore version"));
            }
            ArtifactEdit::Restore { .. } => {}
        }
        let key = ledger_key(&req.request, "update");
        let payload_sha256 = update_payload(&req);
        // Step 2: the ledger, the latest version and the patch base in one snapshot.
        let (text, change) = {
            let _gate = self.inner.gate.read().unwrap_or_else(|p| p.into_inner());
            let mut conn = self.reader()?;
            let tx = conn.transaction().map_err(sql)?;
            if let Some(key) = &key
                && let Some(hit) =
                    ledger_lookup(&tx, key, &payload_sha256, self.now(), &self.inner.limits)?
            {
                drop(tx);
                drop(conn);
                drop(_gate);
                return self.finish_replay(key, hit);
            }
            let artifact = load_artifact(&tx, &req.artifact_id)?
                .ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
            if artifact.latest_version != req.expected_version {
                return Err(err(
                    Code::VersionConflict,
                    "expected version is not the latest",
                ));
            }
            match req.edit {
                ArtifactEdit::Replace { text } => (text, ArtifactChange::Replace),
                ArtifactEdit::Restore { version } => {
                    let version = load_version(&tx, &req.artifact_id, version)?
                        .ok_or_else(|| err(Code::NotFound, "artifact version not found"))?;
                    let compressed = self.read_blob_bytes(&version)?;
                    tx.finish().map_err(sql)?;
                    drop(conn);
                    drop(_gate);
                    (
                        decode_text(&self.inner.limits, &version, &compressed)?,
                        ArtifactChange::Restore,
                    )
                }
                ArtifactEdit::Patch { old_text, new_text } => {
                    let version = load_version(&tx, &req.artifact_id, req.expected_version)?
                        .ok_or_else(|| err(Code::Corrupt, "latest version row is missing"))?;
                    let compressed = self.read_blob_bytes(&version)?;
                    tx.finish().map_err(sql)?;
                    drop(conn);
                    drop(_gate);
                    let base = decode_text(&self.inner.limits, &version, &compressed)?;
                    let text =
                        diff::apply_patch(&base, &old_text, &new_text).map_err(|e| match e {
                            diff::PatchError::NotFound => {
                                err(Code::PatchNotFound, "patch text was not found")
                            }
                            diff::PatchError::Ambiguous => {
                                err(Code::PatchAmbiguous, "patch text occurs more than once")
                            }
                        })?;
                    (text, ArtifactChange::Patch)
                }
            }
        };
        self.check_text(&text)?;
        let prepared = Prepared::new(&text)?;
        let plan = Plan {
            key,
            payload_sha256,
            target: Target::Update {
                artifact_id: req.artifact_id,
                expected_version: req.expected_version,
                change,
            },
            prepared,
        };
        self.commit_write(plan).map_err(ArtifactStoreError::from)
    }

    fn check_text(&self, text: &str) -> Result<(), ArtifactStoreError> {
        if text.len() as u64 > self.inner.limits.max_text_bytes {
            return Err(err(Code::TooLarge, "artifact text is over the size limit"));
        }
        Ok(())
    }

    /// A ledger hit: bump its last use (LRU) and return the replay or the conflict.
    fn finish_replay(
        &self,
        key: &LedgerKey,
        hit: LedgerHit,
    ) -> Result<WriteOutcome, ArtifactStoreError> {
        if hit.is_ok() {
            let conn = self.writer();
            let _ = conn.execute(
                "UPDATE request_ledger SET last_used_at_ms = ?5 WHERE host_id = ?1 AND caller_scope = ?2 AND op_kind = ?3 AND client_request_id = ?4",
                params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id, to_i64(self.now())],
            );
        }
        hit
    }

    /// Steps 3-8 of the write protocol (design section 5).
    fn commit_write(&self, plan: Plan) -> Result<WriteOutcome, Stop> {
        let limits = &self.inner.limits;
        // Step 3: free-space floor, fail closed when it cannot be read.
        let free = disk::available_bytes(&self.inner.root)
            .ok_or_else(|| err(Code::DiskSpaceLow, "free disk space could not be read"))?;
        if free < limits.min_free_disk_bytes {
            return Err(err(Code::DiskSpaceLow, "the data volume is low on free space").into());
        }
        let sha = plan.prepared.sha.clone();
        let intent_id = new_hex_id();
        // Step 4: transaction A reserves quota with an intent.
        let writes_file = {
            let mut conn = self.writer();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            if let Some(key) = &plan.key
                && let Some(hit) =
                    ledger_lookup(&tx, key, &plan.payload_sha256, self.now(), limits)?
            {
                drop(tx);
                drop(conn);
                return Ok(self.finish_replay(key, hit)?);
            }
            check_target(&tx, &plan.target, limits)?;
            // A row being deleted is no dedup target: this writer brings its own file.
            let blob_exists = matches!(blob_row(&tx, &sha)?, Some((_, _, true)));
            let reserve = if blob_exists {
                0
            } else {
                plan.prepared.compressed.len() as u64
            };
            if reserve > 0 {
                let usage = usage_of(&tx, limits)?;
                if usage.stored_bytes.saturating_add(reserve) > limits.hard_stored_bytes {
                    return Err(
                        err(Code::QuotaExceeded, "the artifact storage quota is full").into(),
                    );
                }
            }
            tx.execute(
                "INSERT INTO pending_blob_writes (intent_id, blob_sha256, stored_bytes, writes_file, state, created_at_ms) VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
                params![intent_id, sha, to_i64(reserve), !blob_exists, to_i64(self.now())],
            )
            .map_err(sql)?;
            tx.commit().map_err(sql)?;
            !blob_exists
        };
        match self.publish_and_commit(&plan, &intent_id, writes_file) {
            Ok(Committed::Done(outcome, pruned)) => {
                self.fail(FailPoint::AfterCommit)?;
                if pruned {
                    let _ = self.gc();
                }
                self.after_write();
                Ok(outcome)
            }
            Ok(Committed::Ledger(hit)) => {
                self.abort(&intent_id, &sha);
                if let Some(key) = &plan.key {
                    return Ok(self.finish_replay(key, hit)?);
                }
                Ok(hit?)
            }
            Err(Stop::Err(e)) => {
                self.abort(&intent_id, &sha);
                Err(Stop::Err(e))
            }
            #[cfg(test)]
            Err(Stop::Crash) => Err(Stop::Crash),
        }
    }

    /// Steps 5-7: tmp file, publication, durable handoff, transaction B.
    fn publish_and_commit(
        &self,
        plan: &Plan,
        intent_id: &str,
        writes_file: bool,
    ) -> Result<Committed, Stop> {
        let root = &self.inner.root;
        let limits = &self.inner.limits;
        let sha = &plan.prepared.sha;
        self.fail(FailPoint::BeforeTmp)?;
        if writes_file {
            let tmp = blobs::tmp_path(root, intent_id);
            blobs::write_tmp(&tmp, &plan.prepared.compressed)
                .map_err(io_err("could not write the artifact blob"))?;
            self.fail(FailPoint::BeforeRename)?;
            let _publish = lock(&self.inner.publish);
            blobs::publish(root, &tmp, sha)
                .map_err(io_err("could not publish the artifact blob"))?;
        }
        blobs::sync_chain(root, sha)
            .map_err(io_err("could not sync the artifact blob directories"))?;
        self.fail(FailPoint::AfterRename)?;

        // Step 7: transaction B.
        // An update may prune the version a frame shows: no storage call of that frame runs
        // across the commit (P1-C review r2). Same order as delete: KV gate, then the writer.
        let _kv_gate = matches!(plan.target, Target::Update { .. }).then(|| {
            self.inner
                .kv_gate
                .write()
                .unwrap_or_else(|p| p.into_inner())
        });
        let mut conn = self.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let now = self.now();
        if let Some(key) = &plan.key
            && let Some(hit) = ledger_lookup(&tx, key, &plan.payload_sha256, now, limits)?
        {
            return Ok(Committed::Ledger(hit));
        }
        let previous = check_target(&tx, &plan.target, limits)?;
        match blob_row(&tx, sha)? {
            Some((_, _, true)) => {
                tx.execute(
                    "UPDATE blobs SET ref_count = ref_count + 1, unreferenced_at_ms = NULL WHERE blob_sha256 = ?1",
                    params![sha],
                )
                .map_err(sql)?;
            }
            // GC marked the row deleting and may have unlinked its file; this writer published
            // its own file after that (publication waits for GC's publish lock), so revive it.
            Some((_, _, false)) if writes_file => {
                tx.execute(
                    "UPDATE blobs SET state = 'live', ref_count = 1, unreferenced_at_ms = NULL, stored_bytes = ?2, raw_bytes = ?3 WHERE blob_sha256 = ?1",
                    params![sha, to_i64(plan.prepared.compressed.len() as u64), to_i64(plan.prepared.raw_bytes)],
                )
                .map_err(sql)?;
            }
            None if writes_file => {
                tx.execute(
                    "INSERT INTO blobs (blob_sha256, stored_bytes, raw_bytes, ref_count, created_at_ms) VALUES (?1, ?2, ?3, 1, ?4)",
                    params![sha, to_i64(plan.prepared.compressed.len() as u64), to_i64(plan.prepared.raw_bytes), to_i64(now)],
                )
                .map_err(sql)?;
            }
            // A dedup intent pins its live blob row against GC; anything else breaks that invariant.
            _ => return Err(err(Code::Corrupt, "deduplicated blob row disappeared").into()),
        }
        let stored_bytes = blob_row(&tx, sha)?.map_or(0, |(stored, _, _)| stored);
        let (artifact_id, version) = match &plan.target {
            Target::Create {
                artifact_id,
                title,
                kind,
                project_id,
                thread_id,
                origin,
                capabilities,
            } => {
                let version_id = new_version_id();
                tx.execute(
                    "INSERT INTO artifacts (artifact_id, title, kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms, origin) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8, ?9, ?9, ?10)",
                    params![
                        artifact_id.as_str(),
                        title,
                        kind.as_str(),
                        ArtifactStatus::Active.as_str(),
                        project_id,
                        thread_id.as_ref().map(ThreadId::as_str),
                        version_id.as_str(),
                        serde_json::to_string(capabilities).unwrap_or_else(|_| "{}".into()),
                        to_i64(now),
                        origin.as_str(),
                    ],
                )
                .map_err(sql)?;
                insert_version(
                    &tx,
                    artifact_id,
                    1,
                    &version_id,
                    sha,
                    &plan.prepared,
                    stored_bytes,
                    ArtifactChange::Create,
                    now,
                )?;
                (artifact_id.clone(), 1u32)
            }
            Target::Update {
                artifact_id,
                change,
                ..
            } => {
                let next = previous + 1;
                let version_id = new_version_id();
                insert_version(
                    &tx,
                    artifact_id,
                    next,
                    &version_id,
                    sha,
                    &plan.prepared,
                    stored_bytes,
                    change.clone(),
                    now,
                )?;
                tx.execute(
                    "UPDATE artifacts SET latest_version = ?2, latest_version_id = ?3, updated_at_ms = ?4 WHERE artifact_id = ?1",
                    params![artifact_id.as_str(), next, version_id.as_str(), to_i64(now)],
                )
                .map_err(sql)?;
                (artifact_id.clone(), next)
            }
        };
        let pruned = prune_rolling(&tx, &artifact_id, limits.max_rolling_versions)?;
        stamp_unreferenced(&tx, now)?;
        let artifact = load_artifact(&tx, &artifact_id)?
            .ok_or_else(|| err(Code::Corrupt, "artifact row disappeared"))?;
        let version_record = load_version(&tx, &artifact_id, version)?
            .ok_or_else(|| err(Code::Corrupt, "version row disappeared"))?;
        let outcome = WriteOutcome {
            artifact,
            version: version_record,
            replayed: false,
        };
        if let Some(key) = &plan.key {
            ledger_insert(&tx, key, &plan.payload_sha256, &outcome, now, limits)?;
        }
        tx.execute(
            "DELETE FROM pending_blob_writes WHERE intent_id = ?1",
            params![intent_id],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
        Ok(Committed::Done(outcome, pruned > 0))
    }

    /// The abort path (design section 5): always remove this writer's tmp file, remove the final
    /// file when nothing else names the hash, then drop the intent (or mark it `aborted` when an
    /// unlink failed, keeping its bytes counted). Errors leave the intent for recovery.
    fn abort(&self, intent_id: &str, sha: &str) {
        let root = &self.inner.root;
        let mut unlinked = self.unlink_checked(&blobs::tmp_path(root, intent_id));
        let _publish = lock(&self.inner.publish);
        let mut conn = self.writer();
        let Ok(tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate) else {
            return;
        };
        let Ok(shared) = hash_in_use(&tx, sha, Some(intent_id)) else {
            return;
        };
        if !shared {
            unlinked &= self.unlink_checked(&blobs::final_path(root, sha));
        }
        let statement = if unlinked {
            "DELETE FROM pending_blob_writes WHERE intent_id = ?1"
        } else {
            "UPDATE pending_blob_writes SET state = 'aborted' WHERE intent_id = ?1"
        };
        if tx.execute(statement, params![intent_id]).is_ok() {
            let _ = tx.commit();
        }
    }

    /// Unlinks a file (missing is success); false when it failed (or a test injected a failure).
    fn unlink_checked(&self, path: &Path) -> bool {
        #[cfg(test)]
        if self
            .inner
            .fail
            .as_ref()
            .is_some_and(|f| f(FailPoint::AbortUnlink) == FailAction::FailIo)
        {
            return false;
        }
        blobs::remove_if_exists(path).is_ok()
    }

    fn after_write(&self) {
        let n = self
            .inner
            .writes_since_maintenance
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        if n >= MAINTENANCE_INTERVAL {
            self.maintain();
        }
    }

    /// GC (design section 5, P1-C section 6): releases `aborted` intents whose files can now go
    /// and unlinks blobs that no version and no intent names and that lost their last version at
    /// least [ArtifactLimits::blob_gc_grace_ms] ago. Returns how many blob rows it removed.
    fn gc(&self) -> Result<u64, Stop> {
        let root = &self.inner.root;
        let cutoff = to_i64(
            self.now()
                .saturating_sub(self.inner.limits.blob_gc_grace_ms),
        );
        let _gate = self.inner.gate.write().unwrap_or_else(|p| p.into_inner());
        let _publish = lock(&self.inner.publish);
        let mut conn = self.writer();
        // Aborted intents.
        let aborted: Vec<(String, String)> = {
            let mut stmt = conn
                .prepare("SELECT intent_id, blob_sha256 FROM pending_blob_writes WHERE state = 'aborted'")
                .map_err(sql)?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?
        };
        for (intent_id, sha) in aborted {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            let mut ok = blobs::remove_if_exists(&blobs::tmp_path(root, &intent_id)).is_ok();
            if !hash_in_use(&tx, &sha, Some(&intent_id))? {
                ok &= self.gc_unlink(&blobs::final_path(root, &sha))?;
            }
            if ok {
                tx.execute(
                    "DELETE FROM pending_blob_writes WHERE intent_id = ?1",
                    params![intent_id],
                )
                .map_err(sql)?;
            }
            tx.commit().map_err(sql)?;
        }
        // Unreferenced blobs, in two steps so a row never claims a file that is gone while it
        // still looks live: mark it `deleting` (still counted, never a dedup target), unlink,
        // then drop the row. A failure between the steps leaves a counted `deleting` row that
        // the next pass (or open) finishes, or that a writer of the same text revives. Marking
        // checks the version rows themselves, not only the counter, and waits out the grace.
        let zero: Vec<String> = {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT blob_sha256 FROM blobs WHERE {COLLECTABLE}"
                ))
                .map_err(sql)?;
            stmt.query_map(params![cutoff], |r| r.get(0))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?
        };
        let mut removed = 0;
        for sha in zero {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            let marked = tx
                .execute(
                    &format!("UPDATE blobs SET state = 'deleting' WHERE blob_sha256 = ?2 AND {COLLECTABLE}"),
                    params![cutoff, sha],
                )
                .map_err(sql)?;
            tx.commit().map_err(sql)?;
            if marked == 0 || !self.gc_unlink(&blobs::final_path(root, &sha))? {
                continue;
            }
            self.fail(FailPoint::GcAfterUnlink)?;
            let dropped = conn
                .execute(
                    "DELETE FROM blobs WHERE blob_sha256 = ?1 AND state = 'deleting' AND NOT EXISTS (SELECT 1 FROM pending_blob_writes p WHERE p.blob_sha256 = ?1)",
                    params![sha],
                )
                .map_err(sql)?;
            removed += dropped as u64;
        }
        Ok(removed)
    }

    fn gc_unlink(&self, path: &Path) -> Result<bool, Stop> {
        #[cfg(test)]
        if let Some(f) = self.inner.fail.as_ref() {
            match f(FailPoint::GcUnlink) {
                FailAction::FailIo => return Ok(false),
                FailAction::Crash => return Err(Stop::Crash),
                FailAction::Exit => std::process::exit(77),
                FailAction::Continue => {}
            }
        }
        Ok(blobs::remove_if_exists(path).is_ok())
    }

    /// WAL and space maintenance: GC, `incremental_vacuum`, checkpoints (design section 6).
    pub fn maintain(&self) -> MaintenanceReport {
        let _ = self.gc();
        self.inner
            .writes_since_maintenance
            .store(0, Ordering::Relaxed);
        let report = {
            let conn = self.writer();
            sqlite::maintain(&conn, &self.inner.db_path)
        };
        let _ = sqlite::harden_files(&self.inner.db_path);
        report
    }

    // ---------- metadata ----------

    /// Clears `thread_id` on every artifact of a thread deleted for good; keeps everything else.
    /// Returns how many artifacts it detached.
    pub fn detach_thread(&self, thread_id: &ThreadId) -> Result<u64, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        let conn = self.writer();
        let n = conn
            .execute(
                "UPDATE artifacts SET thread_id = NULL WHERE thread_id = ?1",
                params![thread_id.as_str()],
            )
            .map_err(sql)?;
        Ok(n as u64)
    }

    /// The distinct threads artifacts still point at (the host detaches the ones that are gone).
    pub fn thread_ids(&self) -> Result<Vec<ThreadId>, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let conn = self.reader()?;
        let mut stmt = conn
            .prepare("SELECT DISTINCT thread_id FROM artifacts WHERE thread_id IS NOT NULL ORDER BY thread_id")
            .map_err(sql)?;
        stmt.query_map([], |r| r.get::<_, String>(0).map(ThreadId::new))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)
    }

    /// Deletes an artifact for good: its row and every version (pinned ones too), in one
    /// transaction, then GC unlinks the blobs no other version names. A version a later phase
    /// holds (share, offline snapshot) keeps the whole artifact (`invalid_request`). Returns the
    /// record as it was. Earlier request-ledger answers stay replayable (design section 7).
    pub fn delete(&self, req: &DeleteArtifact) -> Result<DeleteOutcome, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        // No storage call runs while the artifact and its storage file go (P1-C).
        #[cfg(test)]
        self.inner.kv_gate_waiters.fetch_add(1, Ordering::SeqCst);
        let kv_gate = self
            .inner
            .kv_gate
            .write()
            .unwrap_or_else(|p| p.into_inner());
        if !req.artifact_id.is_well_formed() || req.expected_version == Some(0) {
            return Err(err(Code::InvalidRequest, "invalid artifact delete"));
        }
        if let Some(key) = &req.request {
            validate_key(key)?;
        }
        let key = ledger_key(&req.request, "delete");
        let payload_sha256 = payload_hash(&serde_json::json!([
            "delete",
            req.artifact_id.as_str(),
            req.expected_version
        ]));
        let record = {
            let mut conn = self.writer();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            let now = self.now();
            // The ledger comes first, so a retry of a committed delete replays instead of
            // answering not_found.
            if let Some(key) = &key
                && let Some(row) = ledger_row(&tx, key, &payload_sha256, now, &self.inner.limits)?
            {
                let artifact: ArtifactRecord = serde_json::from_str(&row?)
                    .map_err(|_| err(Code::Corrupt, "bad request ledger row"))?;
                tx.execute(
                    "UPDATE request_ledger SET last_used_at_ms = ?5 WHERE host_id = ?1 AND caller_scope = ?2 AND op_kind = ?3 AND client_request_id = ?4",
                    params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id, to_i64(now)],
                )
                .map_err(sql)?;
                tx.commit().map_err(sql)?;
                return Ok(DeleteOutcome {
                    artifact,
                    replayed: true,
                });
            }
            let record = load_artifact(&tx, &req.artifact_id)?
                .ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
            if req
                .expected_version
                .is_some_and(|expected| expected != record.latest_version)
            {
                return Err(err(
                    Code::VersionConflict,
                    "expected version is not the latest",
                ));
            }
            let held: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM artifact_versions WHERE artifact_id = ?1 AND hold_count > 0)",
                    params![req.artifact_id.as_str()],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if held {
                return Err(err(
                    Code::InvalidRequest,
                    "a version of this artifact is held",
                ));
            }
            tx.execute(
                "UPDATE blobs SET ref_count = ref_count - (SELECT COUNT(*) FROM artifact_versions v WHERE v.artifact_id = ?1 AND v.blob_sha256 = blobs.blob_sha256) WHERE blob_sha256 IN (SELECT blob_sha256 FROM artifact_versions WHERE artifact_id = ?1)",
                params![req.artifact_id.as_str()],
            )
            .map_err(sql)?;
            stamp_unreferenced(&tx, now)?;
            tx.execute(
                "DELETE FROM artifact_versions WHERE artifact_id = ?1",
                params![req.artifact_id.as_str()],
            )
            .map_err(sql)?;
            tx.execute(
                "DELETE FROM artifacts WHERE artifact_id = ?1",
                params![req.artifact_id.as_str()],
            )
            .map_err(sql)?;
            if let Some(key) = &key {
                let json = serde_json::to_string(&record)
                    .map_err(|_| err(Code::Corrupt, "could not encode a delete result"))?;
                ledger_insert_json(&tx, key, &payload_sha256, &json, now, &self.inner.limits)?;
            }
            tx.commit().map_err(sql)?;
            record
        };
        // Its storage goes with it (a failure leaves an orphan the next open sweeps).
        let _ = self.inner.kv.remove_artifact(&req.artifact_id);
        drop(kv_gate);
        // Unreferenced blobs past their grace go now (none of this delete's: their grace just
        // started); a failed pass leaves counted rows the next pass finishes.
        let _ = self.gc();
        self.after_write();
        Ok(DeleteOutcome {
            artifact: record,
            replayed: false,
        })
    }

    /// Pins a version so retention never prunes it; the pin past the per-artifact cap is refused.
    pub fn pin_version(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
    ) -> Result<(), ArtifactStoreError> {
        self.set_pinned(artifact_id, version, true)
    }

    /// Unpins a version; it becomes rolling again and the next write may prune it.
    pub fn unpin_version(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
    ) -> Result<(), ArtifactStoreError> {
        self.set_pinned(artifact_id, version, false)
    }

    /// The record and its retained versions, newest first (the UI's `artifact_get` answer).
    pub fn detail(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        let artifact = self.get(artifact_id)?;
        let mut versions = self.versions(artifact_id)?;
        versions.reverse();
        Ok(ArtifactDetailValue { artifact, versions })
    }

    /// Pins or unpins one version (`artifact_set_pinned`, the 25-pin cap applies), then answers
    /// [Self::detail].
    pub fn set_pinned_detail(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
        pinned: bool,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        self.set_pinned(artifact_id, version, pinned)?;
        self.detail(artifact_id)
    }

    fn set_pinned(
        &self,
        artifact_id: &ArtifactId,
        version: u32,
        pinned: bool,
    ) -> Result<(), ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        let mut conn = self.writer();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        let row = load_version(&tx, artifact_id, version)?
            .ok_or_else(|| err(Code::NotFound, "artifact version not found"))?;
        if row.pinned == pinned {
            return Ok(());
        }
        if pinned {
            let count: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM artifact_versions WHERE artifact_id = ?1 AND pinned = 1",
                    params![artifact_id.as_str()],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if to_u64(count) >= u64::from(self.inner.limits.max_pinned_versions) {
                return Err(err(
                    Code::PinnedVersionLimitExceeded,
                    "this artifact has the most pinned versions allowed",
                ));
            }
        }
        tx.execute(
            "UPDATE artifact_versions SET pinned = ?3 WHERE artifact_id = ?1 AND version = ?2",
            params![artifact_id.as_str(), version, pinned],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)
    }
}

/// Takes the exclusive store lock, polling for up to `wait` while another holder lets go.
fn lock_store(file: &File, wait: std::time::Duration) -> Result<(), ArtifactStoreError> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(LOCK_POLL);
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(err(Code::Locked, "another process owns the artifact store"));
            }
            Err(std::fs::TryLockError::Error(_)) => {
                return Err(err(Code::IoError, "could not lock the artifact store"));
            }
        }
    }
}

fn open_lock_file(path: &Path) -> Result<File, ArtifactStoreError> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_file()) {
        return Err(err(Code::IoError, "artifact store lock is not a file"));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(io_err("could not open the artifact store lock"))
}

fn new_version_id() -> ArtifactVersionId {
    ArtifactVersionId::new(format!("{}{}", ArtifactVersionId::PREFIX, new_hex_id()))
}

const CURSOR_PREFIX: &str = "c1.";

/// `c1.<createdAtMs>.<artifactId>`: the last artifact of a page.
fn encode_cursor(record: &ArtifactRecord) -> String {
    format!(
        "{CURSOR_PREFIX}{}.{}",
        record.created_at_ms, record.artifact_id
    )
}

fn decode_cursor(cursor: &str) -> Result<(u64, ArtifactId), ArtifactStoreError> {
    cursor
        .strip_prefix(CURSOR_PREFIX)
        .and_then(|rest| rest.split_once('.'))
        .and_then(|(ms, id)| {
            let id = ArtifactId::new(id);
            (id.is_well_formed() && !ms.starts_with('+'))
                .then(|| ms.parse::<u64>().ok().map(|ms| (ms, id)))
                .flatten()
        })
        .ok_or_else(|| err(Code::InvalidRequest, "invalid artifact list cursor"))
}

/// Decodes and verifies a version's text: the decode guard, its recorded length, hash and UTF-8.
fn decode_text(
    limits: &ArtifactLimits,
    version: &ArtifactVersionRecord,
    compressed: &[u8],
) -> Result<String, ArtifactStoreError> {
    let raw = blobs::decode_bounded(compressed, limits.max_decode_bytes, version.raw_bytes)
        .map_err(|e| match e {
            blobs::DecodeError::TooLarge => err(
                Code::DecodeLimitExceeded,
                "artifact blob expands past the decode limit",
            ),
            blobs::DecodeError::Corrupt => err(Code::Corrupt, "artifact blob is not valid zstd"),
        })?;
    if raw.len() as u64 != version.raw_bytes || sha256_hex(&raw) != version.content_sha256 {
        return Err(err(
            Code::Corrupt,
            "artifact blob does not match its version",
        ));
    }
    String::from_utf8(raw).map_err(|_| err(Code::Corrupt, "artifact blob is not UTF-8"))
}

fn usage_of(
    conn: &Connection,
    limits: &ArtifactLimits,
) -> Result<ArtifactUsage, ArtifactStoreError> {
    let (artifacts, committed, reserved): (i64, i64, i64) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM artifacts), (SELECT COALESCE(SUM(stored_bytes), 0) FROM blobs), (SELECT COALESCE(SUM(stored_bytes), 0) FROM pending_blob_writes)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(sql)?;
    let (committed, reserved) = (to_u64(committed), to_u64(reserved));
    let stored = committed.saturating_add(reserved);
    Ok(ArtifactUsage {
        artifacts: to_u64(artifacts),
        committed_bytes: committed,
        reserved_bytes: reserved,
        stored_bytes: stored,
        soft_limit_exceeded: stored > limits.soft_stored_bytes,
    })
}

/// Checks a write's target inside a transaction: the artifact cap for create; existence and
/// `expectedVersion` for update (returns the latest version).
fn check_target(
    tx: &Transaction<'_>,
    target: &Target,
    limits: &ArtifactLimits,
) -> Result<u32, ArtifactStoreError> {
    match target {
        Target::Create { .. } => {
            let count: i64 = tx
                .query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0))
                .map_err(sql)?;
            if to_u64(count) >= limits.max_artifacts {
                return Err(err(
                    Code::ArtifactLimitExceeded,
                    "this host has the most artifacts allowed",
                ));
            }
            Ok(0)
        }
        Target::Update {
            artifact_id,
            expected_version,
            ..
        } => {
            let latest: Option<u32> = tx
                .query_row(
                    "SELECT latest_version FROM artifacts WHERE artifact_id = ?1",
                    params![artifact_id.as_str()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            let latest = latest.ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
            if latest != *expected_version {
                return Err(err(
                    Code::VersionConflict,
                    "expected version is not the latest",
                ));
            }
            Ok(latest)
        }
    }
}

/// `(stored_bytes, ref_count, live)` of a blob row (`live` is false while GC deletes it).
fn blob_row(conn: &Connection, sha: &str) -> Result<Option<(u64, i64, bool)>, ArtifactStoreError> {
    conn.query_row(
        "SELECT stored_bytes, ref_count, state = 'live' FROM blobs WHERE blob_sha256 = ?1",
        params![sha],
        |r| Ok((to_u64(r.get(0)?), r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(sql)
}

/// Whether a blob row or an intent (other than `except`) names the hash.
fn hash_in_use(
    conn: &Connection,
    sha: &str,
    except: Option<&str>,
) -> Result<bool, ArtifactStoreError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM blobs WHERE blob_sha256 = ?1) OR EXISTS (SELECT 1 FROM pending_blob_writes WHERE blob_sha256 = ?1 AND intent_id IS NOT ?2)",
        params![sha, except],
        |r| r.get(0),
    )
    .map_err(sql)
}

#[allow(clippy::too_many_arguments)] // reason: one INSERT's columns, all from transaction B's locals
fn insert_version(
    tx: &Transaction<'_>,
    artifact_id: &ArtifactId,
    version: u32,
    version_id: &ArtifactVersionId,
    sha: &str,
    prepared: &Prepared,
    stored_bytes: u64,
    change: ArtifactChange,
    now: u64,
) -> Result<(), ArtifactStoreError> {
    tx.execute(
        "INSERT INTO artifact_versions (artifact_id, version, version_id, blob_sha256, raw_bytes, stored_bytes, pinned, hold_count, change, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7, ?8)",
        params![
            artifact_id.as_str(),
            version,
            version_id.as_str(),
            sha,
            to_i64(prepared.raw_bytes),
            to_i64(stored_bytes),
            change.as_str(),
            to_i64(now)
        ],
    )
    .map_err(sql)?;
    Ok(())
}

/// Blob rows GC may mark `deleting` (and rows already marked), with `?1` the grace cutoff: no
/// intent names the hash, and either the row is being deleted already or no version row names
/// it (checked against the versions, not only the counter) and it lost its last version at or
/// before the cutoff. Pinned versions are never pruned and held ones block delete, so their blobs
/// always have a version row.
const COLLECTABLE: &str = "NOT EXISTS (SELECT 1 FROM pending_blob_writes p WHERE p.blob_sha256 = blobs.blob_sha256) AND (state = 'deleting' OR (ref_count <= 0 AND unreferenced_at_ms IS NOT NULL AND unreferenced_at_ms <= ?1 AND NOT EXISTS (SELECT 1 FROM artifact_versions v WHERE v.blob_sha256 = blobs.blob_sha256)))";

/// Starts the GC grace of every blob that just lost its last version (`ref_count` reached 0 in
/// this transaction); a row already counting keeps its older stamp.
fn stamp_unreferenced(tx: &Transaction<'_>, now: u64) -> Result<(), ArtifactStoreError> {
    tx.execute(
        "UPDATE blobs SET unreferenced_at_ms = ?1 WHERE ref_count <= 0 AND unreferenced_at_ms IS NULL",
        params![to_i64(now)],
    )
    .map_err(sql)?;
    Ok(())
}

/// Prunes the oldest rolling (neither pinned nor held) versions beyond `keep`; the latest is the
/// newest rolling version and always stays. Returns how many it pruned.
fn prune_rolling(
    tx: &Transaction<'_>,
    artifact_id: &ArtifactId,
    keep: u32,
) -> Result<u64, ArtifactStoreError> {
    let doomed: Vec<(u32, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT version, blob_sha256 FROM artifact_versions WHERE artifact_id = ?1 AND pinned = 0 AND hold_count = 0 ORDER BY version DESC LIMIT -1 OFFSET ?2",
            )
            .map_err(sql)?;
        stmt.query_map(params![artifact_id.as_str(), keep.max(1)], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?
    };
    for (version, sha) in &doomed {
        tx.execute(
            "DELETE FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2",
            params![artifact_id.as_str(), version],
        )
        .map_err(sql)?;
        tx.execute(
            "UPDATE blobs SET ref_count = ref_count - 1 WHERE blob_sha256 = ?1",
            params![sha],
        )
        .map_err(sql)?;
    }
    Ok(doomed.len() as u64)
}

fn row_to_artifact(r: &rusqlite::Row<'_>) -> rusqlite::Result<(ArtifactRecord, String)> {
    let kind: String = r.get(2)?;
    let status: String = r.get(3)?;
    let caps: String = r.get(8)?;
    let origin: String = r.get(11)?;
    Ok((
        ArtifactRecord {
            artifact_id: ArtifactId::new(r.get::<_, String>(0)?),
            title: r.get(1)?,
            kind: serde_json::from_value(serde_json::Value::String(kind))
                .unwrap_or(ArtifactKind::Unknown(String::new())),
            status: serde_json::from_value(serde_json::Value::String(status))
                .unwrap_or(ArtifactStatus::Unknown(String::new())),
            project_id: r.get(4)?,
            thread_id: r.get::<_, Option<String>>(5)?.map(ThreadId::new),
            latest_version: r.get(6)?,
            latest_version_id: ArtifactVersionId::new(r.get::<_, String>(7)?),
            capabilities: ArtifactCapabilities::default(),
            origin: serde_json::from_value(serde_json::Value::String(origin))
                .unwrap_or(ArtifactOrigin::Unknown(String::new())),
            created_at_ms: to_u64(r.get(9)?),
            updated_at_ms: to_u64(r.get(10)?),
        },
        caps,
    ))
}

const ARTIFACT_COLUMNS: &str = "artifact_id, title, kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms, origin";

fn with_capabilities(
    (mut record, caps): (ArtifactRecord, String),
) -> Result<ArtifactRecord, ArtifactStoreError> {
    record.capabilities =
        serde_json::from_str(&caps).map_err(|_| err(Code::Corrupt, "bad artifact capabilities"))?;
    Ok(record)
}

fn load_artifact(
    conn: &Connection,
    artifact_id: &ArtifactId,
) -> Result<Option<ArtifactRecord>, ArtifactStoreError> {
    let row = conn
        .query_row(
            &format!("SELECT {ARTIFACT_COLUMNS} FROM artifacts WHERE artifact_id = ?1"),
            params![artifact_id.as_str()],
            row_to_artifact,
        )
        .optional()
        .map_err(sql)?;
    row.map(with_capabilities).transpose()
}

const VERSION_COLUMNS: &str = "artifact_id, version, version_id, blob_sha256, raw_bytes, stored_bytes, pinned, change, created_at_ms";

fn row_to_version(r: &rusqlite::Row<'_>) -> rusqlite::Result<ArtifactVersionRecord> {
    let change: String = r.get(7)?;
    Ok(ArtifactVersionRecord {
        artifact_id: ArtifactId::new(r.get::<_, String>(0)?),
        version: r.get(1)?,
        version_id: ArtifactVersionId::new(r.get::<_, String>(2)?),
        content_sha256: r.get(3)?,
        raw_bytes: to_u64(r.get(4)?),
        stored_bytes: to_u64(r.get(5)?),
        pinned: r.get(6)?,
        change: serde_json::from_value(serde_json::Value::String(change))
            .unwrap_or(ArtifactChange::Unknown(String::new())),
        created_at_ms: to_u64(r.get(8)?),
    })
}

fn load_version(
    conn: &Connection,
    artifact_id: &ArtifactId,
    version: u32,
) -> Result<Option<ArtifactVersionRecord>, ArtifactStoreError> {
    conn.query_row(
        &format!("SELECT {VERSION_COLUMNS} FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2"),
        params![artifact_id.as_str(), version],
        row_to_version,
    )
    .optional()
    .map_err(sql)
}

fn load_versions(
    conn: &Connection,
    artifact_id: &ArtifactId,
) -> Result<Vec<ArtifactVersionRecord>, ArtifactStoreError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {VERSION_COLUMNS} FROM artifact_versions WHERE artifact_id = ?1 ORDER BY version"
        ))
        .map_err(sql)?;
    stmt.query_map(params![artifact_id.as_str()], row_to_version)
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)
}

/// Looks up a live (unexpired) ledger entry: same payload -> the stored result JSON, different
/// payload -> `idempotency_conflict`.
fn ledger_row(
    conn: &Connection,
    key: &LedgerKey,
    payload_sha256: &str,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<Option<Result<String, ArtifactStoreError>>, ArtifactStoreError> {
    let row: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT payload_sha256, result_json, created_at_ms FROM request_ledger WHERE host_id = ?1 AND caller_scope = ?2 AND op_kind = ?3 AND client_request_id = ?4",
            params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((stored_payload, result_json, created)) = row else {
        return Ok(None);
    };
    if now.saturating_sub(to_u64(created)) >= limits.request_retention_ms {
        return Ok(None);
    }
    if stored_payload != payload_sha256 {
        return Ok(Some(Err(err(
            Code::IdempotencyConflict,
            "client request id was used with a different request",
        ))));
    }
    Ok(Some(Ok(result_json)))
}

/// [ledger_row] for a create or update: the stored [WriteOutcome], marked replayed.
fn ledger_lookup(
    conn: &Connection,
    key: &LedgerKey,
    payload_sha256: &str,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<Option<LedgerHit>, ArtifactStoreError> {
    let Some(row) = ledger_row(conn, key, payload_sha256, now, limits)? else {
        return Ok(None);
    };
    Ok(Some(row.and_then(|json| {
        let mut outcome: WriteOutcome = serde_json::from_str(&json)
            .map_err(|_| err(Code::Corrupt, "bad request ledger row"))?;
        outcome.replayed = true;
        Ok(outcome)
    })))
}

/// Records a committed write and evicts expired and least recently used entries.
fn ledger_insert(
    tx: &Transaction<'_>,
    key: &LedgerKey,
    payload_sha256: &str,
    outcome: &WriteOutcome,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<(), ArtifactStoreError> {
    let result_json = serde_json::to_string(outcome)
        .map_err(|_| err(Code::Corrupt, "could not encode a write result"))?;
    ledger_insert_json(tx, key, payload_sha256, &result_json, now, limits)
}

fn ledger_insert_json(
    tx: &Transaction<'_>,
    key: &LedgerKey,
    payload_sha256: &str,
    result_json: &str,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<(), ArtifactStoreError> {
    let cutoff = now.saturating_sub(limits.request_retention_ms);
    tx.execute(
        "DELETE FROM request_ledger WHERE created_at_ms <= ?1",
        params![to_i64(cutoff)],
    )
    .map_err(sql)?;
    tx.execute(
        "INSERT OR REPLACE INTO request_ledger (host_id, caller_scope, op_kind, client_request_id, payload_sha256, result_json, created_at_ms, last_used_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id, payload_sha256, result_json, to_i64(now)],
    )
    .map_err(sql)?;
    tx.execute(
        "DELETE FROM request_ledger WHERE rowid IN (SELECT rowid FROM request_ledger ORDER BY last_used_at_ms ASC, created_at_ms ASC LIMIT max(0, (SELECT COUNT(*) FROM request_ledger) - ?1))",
        params![to_i64(limits.max_request_entries)],
    )
    .map_err(sql)?;
    Ok(())
}
