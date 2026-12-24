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

mod helpers;
mod store_delete;
mod store_publish;
mod store_read;
mod store_write;
#[allow(unused_imports, reason = "the parent re-exports what helpers defines")]
pub(crate) use helpers::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what store_delete defines"
)]
use store_delete::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what store_publish defines"
)]
use store_publish::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what store_read defines"
)]
use store_read::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what store_write defines"
)]
use store_write::*;

#[cfg(test)]
mod crash_tests;
mod diff;
mod disk;
mod extract;
#[cfg(test)]
mod gc_tests;
pub mod kv;
mod library;
#[cfg(test)]
mod library_bench_tests;
#[cfg(test)]
mod library_tests;
mod library_write;
#[cfg(test)]
mod list_bench_tests;
#[cfg(test)]
mod list_delete_tests;
mod purpose;
mod recovery;
mod schema_v5;
mod search;
#[cfg(test)]
mod search_tests;
mod sqlite;
mod sweep;
#[cfg(test)]
mod sweep_tests;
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
    ArtifactOrigin, ArtifactPurpose, ArtifactRecord, ArtifactStatus, ArtifactTextValue,
    ArtifactVersionId, ArtifactVersionRecord, ArtifactWriteValue, ThreadId,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use disk::available_bytes;
pub use library::{LibraryFilter, LibraryQuery};
pub use recovery::RecoveryReport;
pub use sqlite::MaintenanceReport;
pub use sweep::Sweep;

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

    /// Stops an open at a migration point when a test asks for it.
    #[cfg(test)]
    fn fail_at(&self, point: FailPoint) -> Result<(), ArtifactStoreError> {
        match self
            .fail
            .as_ref()
            .map_or(FailAction::Continue, |f| f(point))
        {
            FailAction::Continue => Ok(()),
            FailAction::Exit => std::process::exit(77),
            FailAction::Crash | FailAction::FailIo => Err(err(Code::IoError, "simulated crash")),
        }
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn fail_at(&self, _point: FailPoint) -> Result<(), ArtifactStoreError> {
        Ok(())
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
    /// Sweep: after the texts were read, before artifacts are filed.
    SweepBeforeFiling,
    /// Migration: after the database was copied, before the first schema step.
    AfterMigrationBackup,
    /// Migration to schema 5: after its columns were filled, before its indexes.
    DuringMigration,
    /// Migration: after a schema step ran, before it commits.
    BeforeMigrationCommit,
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
    pub labels: ArtifactLabels,
    pub text: String,
}

/// How a new artifact is filed in the library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtifactLabels {
    /// What the making agent says it is for; without it the rules decide.
    pub purpose: Option<ArtifactPurpose>,
    /// The bot whose conversation made it; without it the source is the thread, or a person.
    pub bot_id: Option<String>,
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
    /// Hard and soft limit in bytes; they start from `limits` and follow the person's setting.
    byte_limits: RwLock<(u64, u64)>,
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
    #[allow(
        clippy::expect_used,
        reason = "conn is Some from Reader construction until Drop takes it back to the pool"
    )]
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("reader connection")
    }
}

impl std::ops::DerefMut for Reader<'_> {
    #[allow(
        clippy::expect_used,
        reason = "conn is Some from Reader construction until Drop takes it back to the pool"
    )]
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
    /// [purpose::is_interactive] of the text.
    interactive: bool,
    digest: search::Digest,
}

impl Prepared {
    fn new(kind: &ArtifactKind, text: &str) -> Result<Self, ArtifactStoreError> {
        Ok(Self {
            sha: sha256_hex(text.as_bytes()),
            raw_bytes: text.len() as u64,
            compressed: blobs::compress(text.as_bytes())
                .map_err(io_err("could not compress artifact text"))?,
            interactive: purpose::is_interactive(kind, text),
            digest: search::Digest::new(kind, text),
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
        labels: ArtifactLabels,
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
