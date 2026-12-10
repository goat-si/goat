//! Forge-local, lazy JSONL helper supervisor.
//!
//! The command and initialization parameters are trusted host configuration, never user-supplied
//! protocol fields. Stderr is discarded; only fixed errors cross this boundary. Unix retires the
//! process group. Windows can terminate only the direct child.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::io;

use async_trait::async_trait;
use goat2_contracts::PullRequestSummary;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
};

use super::{
    DispatchFence, ExecutionContext, ForgeBackend, ForgeBackendError, ForgeError, ForgeOperation,
    ForgeRead, PullRequestListRef, PullRequestRef, ScopedForgeBackend,
    credentials::{
        CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot,
        CredentialSource,
    },
    protocol::{validate_activity, validate_detail, validate_providers},
};
use crate::secrets::SecretValue;
use futures_util::{FutureExt, future::BoxFuture};

#[path = "helper_pr_reads.rs"]
mod pr_reads;
/// The helper's PR-read answer check, shared with native backends that answer the same reads.
pub(in crate::forge) use self::pr_reads::decode as decode_pr_read;
#[path = "helper_pr_search.rs"]
mod pr_search;
#[path = "helper_repository.rs"]
mod repository;

mod backend;
mod generation;
mod process;
mod receive;
mod scoped;
mod spend;
mod wire;

pub use self::backend::GitLabCliCredentialSource;
#[cfg(test)]
use self::process::initialize_generation;
#[cfg(all(unix, test))]
use self::process::{child_exited_unreaped, lower_helper_priority, signal_then_reap};
pub use self::spend::{SpendOperation, SpendReport, SpendRoute, SpendWindow, parse_spend};
#[cfg(unix)]
use self::wire::errno_location;
use self::{
    generation::encode,
    process::{epoch_ms, wire_identity},
    receive::receive_frame,
    wire::{
        commit_snapshot_revision, late_cleanup, parse_quota, reader_task, record_refusals,
        snapshot_order, writer_task,
    },
};

static NEXT_WIRE_ID: AtomicU64 = AtomicU64::new(1);

const FRAME_MAX: usize = 1_048_576;
const MAX_PENDING: usize = 64;
const MAX_LATE: usize = 64;
const MAX_ID: u64 = 9_007_199_254_740_991;
const QUEUE_CAPACITY: usize = 64;
const QUEUE_BYTES: usize = 64 * 1024 * 1024;
// Only one empty-params shutdown frame can occupy the reserved control capacity.
const SHUTDOWN_BYTES: usize = 128;

/// Trusted launch configuration. Construction performs no I/O.
#[derive(Clone, Debug)]
pub struct HelperConfig {
    /// Absolute path to the real Node (or Electron-as-Node) executable, never a
    /// shim that re-spawns Node. The supervisor relies on its direct child being
    /// the helper for process-group, nice and exit observation, and on the
    /// helper receiving exactly the allowlisted environment.
    pub program: PathBuf,
    /// Arguments identifying the helper entry point.
    pub args: Vec<OsString>,
    /// Initialize params selected by the host, not by a protocol client.
    pub initialize: Value,
    /// Per-call deadline includes waiting for startup, admission, write and response.
    pub timeout: Duration,
    /// Maximum lifetime of a starting generation. `None` uses twice the per-call budget.
    pub initialization_timeout: Option<Duration>,
    /// When `true`, sets `ELECTRON_RUN_AS_NODE=1` on the spawned helper process (for bundled
    /// Electron binaries acting as Node).
    pub run_as_node: bool,
}

/// A single lazily started supervisor shared by all calls to this backend.
pub struct HelperBackend {
    inner: Arc<Inner>,
}

struct Inner {
    config: HelperConfig,
    machine: Mutex<Machine>,
    changed: watch::Sender<u64>,
    pauses: Mutex<HashMap<(CredentialIdentity, PauseMechanism), u64>>,
    /// The helper's last value-free quota report per credential (host diagnostics).
    quota: Mutex<HashMap<CredentialIdentity, QuotaSeen>>,
    refusals: Mutex<HashMap<CredentialIdentity, Vec<Refusal>>>,
}

/// One credential's GitHub buckets as the helper last reported them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaSeen {
    pub buckets: Vec<QuotaBucket>,
    pub observed_at_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaBucket {
    pub resource: String,
    pub limit: u64,
    pub remaining: u64,
    pub reset_at_ms: u64,
    /// Restored from the host after a helper restart, not yet seen on GitHub.
    pub restored: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Refusal {
    pub sequence: u64,
    pub operation: String,
    pub status: u16,
    pub resource: String,
    pub has_retry_after: bool,
    pub has_reset: bool,
    pub kind: String,
    pub attempt: u32,
    pub until: u64,
}
/// One credential's quota and pauses for host diagnostics (no secret, no source fingerprint).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaReport {
    pub identity: CredentialIdentity,
    pub quota: Option<QuotaSeen>,
    /// (mechanism, until in ms since the epoch).
    pub pauses: Vec<(&'static str, u64)>,
    pub refusals: Vec<Refusal>,
}

enum Machine {
    Stopped,
    Starting(Arc<Generation>),
    Ready(Arc<Generation>),
    Stopping(Arc<Generation>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Starting,
    Ready,
    Dead(ForgeError),
}

struct Generation {
    owner: Weak<Inner>,
    pending: Mutex<PendingState>,
    writer: mpsc::Sender<Frame>,
    frame_slots: Arc<Semaphore>,
    frame_bytes: Arc<Semaphore>,
    shutdown_slot: Arc<Semaphore>,
    shutdown_bytes: Arc<Semaphore>,
    status: watch::Sender<Status>,
    stop: watch::Sender<bool>,
    reader_done: watch::Sender<bool>,
    retired: AtomicBool,
    closing: AtomicBool,
    timeout: Duration,
    /// Credentials this helper process already answered with its own pause report (so it applied
    /// the stored pauses sent with every earlier request): it keeps its own state afterwards.
    restored: Mutex<HashSet<CredentialIdentity>>,
    refusal_sequences: Mutex<HashMap<CredentialIdentity, u64>>,
    snapshot_revisions: Mutex<HashMap<CredentialIdentity, u64>>,
}

struct PendingState {
    calls: HashMap<u64, Pending>,
    late: HashMap<u64, Late>,
}
struct Late {
    identity: Option<CredentialIdentity>,
    dispatched: bool,
    expires: tokio::time::Instant,
    kind: LateKind,
}
enum LateKind {
    Request,
    Cancel,
}
struct Pending {
    answer: oneshot::Sender<Result<Value, ForgeError>>,
    dispatched: bool,
    shutdown: bool,
    identity: Option<CredentialIdentity>,
}
struct Frame {
    id: u64,
    bytes: Vec<u8>,
    cancellation: bool,
    fence: Option<DispatchFence>,
    deadline: tokio::time::Instant,
    _slot: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("id", &self.id)
            .field("bytes", &"<redacted>")
            .field("cancellation", &self.cancellation)
            .finish_non_exhaustive()
    }
}

struct PreparedFrame {
    id: u64,
    bytes: Vec<u8>,
    fence: Option<DispatchFence>,
    identity: Option<CredentialIdentity>,
}
impl std::fmt::Debug for PreparedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedFrame")
            .field("id", &self.id)
            .field("bytes", &"<redacted>")
            .finish_non_exhaustive()
    }
}
fn next_id() -> Result<u64, ForgeError> {
    NEXT_WIRE_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
            (id <= MAX_ID).then_some(id + 1)
        })
        .map_err(|_| ForgeError::Transport)
}

/// A wire id for a test to use by hand. Tests must never invent literal ids:
/// NEXT_WIRE_ID is shared by every test in the binary, so a literal can equal
/// an id that a call or cancellation in the same generation is handed.
#[cfg(test)]
fn test_wire_id() -> u64 {
    next_id().expect("forge test wire id")
}

type Spawned = (
    Arc<Generation>,
    (Child, goat2_engine_api::spawn_guard::ProcessTree),
    ChildStdin,
    ChildStdout,
    mpsc::Receiver<Frame>,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PauseMechanism {
    PrimaryQuotaReserve,
    RateLimitBackoff,
    PrimaryCore,
    PrimaryGraphql,
    PrimarySearch,
    PrimaryCodeSearch,
    ReserveCore,
    ReserveGraphql,
    ReserveSearch,
    ReserveCodeSearch,
}
impl PauseMechanism {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "primary-quota-reserve" => Some(Self::PrimaryQuotaReserve),
            "rate-limit-backoff" => Some(Self::RateLimitBackoff),
            "primary-core" => Some(Self::PrimaryCore),
            "primary-graphql" => Some(Self::PrimaryGraphql),
            "primary-search" => Some(Self::PrimarySearch),
            "primary-code_search" => Some(Self::PrimaryCodeSearch),
            "reserve-core" => Some(Self::ReserveCore),
            "reserve-graphql" => Some(Self::ReserveGraphql),
            "reserve-search" => Some(Self::ReserveSearch),
            "reserve-code_search" => Some(Self::ReserveCodeSearch),
            _ => None,
        }
    }
    fn wire(self) -> &'static str {
        match self {
            Self::PrimaryQuotaReserve => "primary-quota-reserve",
            Self::RateLimitBackoff => "rate-limit-backoff",
            Self::PrimaryCore => "primary-core",
            Self::PrimaryGraphql => "primary-graphql",
            Self::PrimarySearch => "primary-search",
            Self::PrimaryCodeSearch => "primary-code_search",
            Self::ReserveCore => "reserve-core",
            Self::ReserveGraphql => "reserve-graphql",
            Self::ReserveSearch => "reserve-search",
            Self::ReserveCodeSearch => "reserve-code_search",
        }
    }
}

pub(super) const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "SYSTEMROOT",
    "WINDIR",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "PROGRAMDATA",
    "SYSTEMDRIVE",
    "COMSPEC",
    "PATHEXT",
];
pub(super) fn validate_summary(
    value: Value,
    request: &PullRequestRef,
) -> Result<PullRequestSummary, ForgeError> {
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    const FIELDS: &[&str] = &[
        "host",
        "repository",
        "number",
        "url",
        "state",
        "title",
        "headBranch",
        "baseBranch",
        "isDraft",
        "updatedAt",
        "syncedAt",
        "author",
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "rebaseRequired",
        "labels",
        "viewerReviewRequested",
        "mergedAt",
        "closedAt",
    ];
    if object.keys().any(|key| !FIELDS.contains(&key.as_str())) {
        return Err(ForgeError::Transport);
    }
    if let Some(labels) = object.get("labels") {
        let valid = labels.as_array().is_some_and(|items| {
            items.len() <= 20
                && items.iter().all(|item| {
                    item.as_object().is_some_and(|label| {
                        label.len() == 2
                            && label
                                .get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|name| {
                                    !name.is_empty()
                                        && name == name.trim()
                                        && name.len() <= 512
                                        && !name.chars().any(char::is_control)
                                })
                            && label.get("color").is_some_and(|color| {
                                color.is_null()
                                    || color.as_str().is_some_and(|color| {
                                        color.len() == 6
                                            && color.bytes().all(|b| b.is_ascii_hexdigit())
                                    })
                            })
                    })
                })
        });
        if !valid {
            return Err(ForgeError::Transport);
        }
    }
    for key in [
        "host",
        "repository",
        "url",
        "state",
        "title",
        "headBranch",
        "baseBranch",
        "syncedAt",
    ] {
        if !object.get(key).is_some_and(Value::is_string) {
            return Err(ForgeError::Transport);
        }
    }
    if !["host", "repository"].iter().all(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    }) || !object.get("isDraft").is_some_and(Value::is_boolean)
        || !object
            .get("updatedAt")
            .is_some_and(|v| v.is_null() || v.is_string())
        || object
            .get("number")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0 && *n <= u32::MAX as u64)
            .is_none()
    {
        return Err(ForgeError::Transport);
    }
    for key in ["additions", "deletions", "changedFiles"] {
        if object
            .get(key)
            .is_some_and(|v| v.as_u64().is_none_or(|n| n > u32::MAX as u64))
        {
            return Err(ForgeError::Transport);
        }
    }
    for key in ["reviewDecision", "checksState", "mergeability"] {
        if object.get(key).is_some_and(|v| !v.is_string()) {
            return Err(ForgeError::Transport);
        }
    }
    if object
        .get("rebaseRequired")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(ForgeError::Transport);
    }
    if object
        .get("viewerReviewRequested")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(ForgeError::Transport);
    }
    for key in ["mergedAt", "closedAt"] {
        if object
            .get(key)
            .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
        {
            return Err(ForgeError::Transport);
        }
    }
    if let Some(author) = object.get("author") {
        let author = author.as_object().ok_or(ForgeError::Transport)?;
        if author
            .keys()
            .any(|key| !["login", "name", "avatarUrl", "isBot"].contains(&key.as_str()))
            || !author.get("login").is_some_and(Value::is_string)
            || !["name", "avatarUrl"].iter().all(|key| {
                author
                    .get(*key)
                    .is_some_and(|v| v.is_null() || v.is_string())
            })
            || author.get("isBot").is_some_and(|v| !v.is_boolean())
        {
            return Err(ForgeError::Transport);
        }
    }
    let summary: PullRequestSummary =
        serde_json::from_value(value).map_err(|_| ForgeError::Transport)?;
    if summary.host != request.host
        || summary.repository != request.repository
        || summary.number != request.number
    {
        return Err(ForgeError::Transport);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod credential_writer_tests;
#[cfg(test)]
mod spend_wire_tests;
