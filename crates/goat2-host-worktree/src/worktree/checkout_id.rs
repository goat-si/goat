//! TOCTOU-safe linked-worktree deletion identity (`checkout_id`) derived from Git's admin
//! `commondir` file, with per-root serialized probes and strict deadlines.
//!
//! Git creates `<common-git-dir>/worktrees/<name>/commondir` once when a linked worktree is
//! added and leaves it untouched across `git worktree move`, `git worktree repair`, and `.git`
//! gitfile rewrites. Deleting and recreating a worktree at the same path creates a fresh
//! `commondir` file with a new modification timestamp and file identity, allowing delete requests
//! to detect path swaps before and after pre-delete archive/cleanup hooks.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use super::directory::normalize;
use super::git::Git;
use super::handles::OpenHandles;
use super::removal::{RemovalInput, RemovalOutcome, remove};
use super::snapshot::SnapshotStore;

/// Strict deadline for `checkout_id` filesystem probes during catalog listing.
pub const CATALOG_PROBE_DEADLINE: Duration = Duration::from_millis(500);

/// Strict deadline for `checkout_id` filesystem probes during delete verification.
pub const DELETE_VERIFY_DEADLINE: Duration = Duration::from_millis(3_000);

/// Typed refusal code emitted when a worktree's live `checkout_id` does not match the request.
pub const WORKTREE_CHANGED_CODE: &str = "worktree_changed";

/// Maximum concurrent catalog `checkout_id` blocking probes across all roots.
const MAX_CATALOG_PROBES: usize = 48;

/// Reserved concurrent `checkout_id` blocking probes for delete verification so hung catalog
/// probes can never starve active deletion checks.
const MAX_DELETE_VERIFY_PROBES: usize = 16;

/// Maximum concurrent probes per mount/parent root so many worktrees on one hung mount cannot
/// exhaust the global probe pool and starve healthy roots.
const MAX_PROBES_PER_MOUNT: usize = 4;

/// Maximum cached per-root probe locks before pruning idle entries.
const MAX_ROOT_LOCKS: usize = 256;

/// Internal sentinel returned from `still_free` when the lease-time recheck detects a swap.
const LEASE_CHECKOUT_MISMATCH_PREFIX: &str = "worktree_changed:checkout_id_mismatch:";

/// Internal sentinel returned from `still_free` when the lease-time recheck times out.
const LEASE_CHECKOUT_TIMEOUT_PREFIX: &str = "worktree_changed:checkout_id_timeout:";

/// Creation-unique identity of a linked Git worktree derived from its admin `commondir` file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CheckoutId(String);

impl CheckoutId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for CheckoutId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for CheckoutId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Purpose of a `checkout_id` probe, selecting its strict wall-clock deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckoutIdProbeKind {
    /// Workspace/worktree catalog listing (500ms strict deadline).
    Catalog,
    /// Pre- and post-hook delete verification (3,000ms strict deadline).
    DeleteVerify,
}

impl CheckoutIdProbeKind {
    pub const fn deadline(self) -> Duration {
        match self {
            Self::Catalog => CATALOG_PROBE_DEADLINE,
            Self::DeleteVerify => DELETE_VERIFY_DEADLINE,
        }
    }
}

/// Why probing a worktree's `checkout_id` failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckoutIdProbeError {
    #[error("path is not a linked Git worktree")]
    NotLinkedWorktree,
    #[error("checkout_id probe timed out after {deadline_ms}ms")]
    TimedOut { deadline_ms: u64 },
    #[error("mount is not responding")]
    NotResponding,
    #[error("could not read linked worktree identity: {0}")]
    Io(String),
}

/// Stage at which delete verification detected a worktree identity mismatch or failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationPhase {
    /// Verified before executing pre-delete archive/cleanup hooks.
    BeforeHooks,
    /// Verified after pre-delete archive/cleanup hooks finished, before deletion.
    AfterHooks,
    /// Re-verified under the exclusive workspace lease right before moving the folder.
    BeforeMove,
}

/// Typed refusal returned by [`remove_checked`] when a TOCTOU guard or pre-delete hook aborts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorktreeDeleteRefusal {
    #[error("{reason}")]
    WorktreeChanged {
        expected: CheckoutId,
        actual: Option<CheckoutId>,
        phase: VerificationPhase,
        reason: String,
    },
    #[error("{reason}")]
    VerificationTimedOut {
        phase: VerificationPhase,
        deadline_ms: u64,
        reason: String,
    },
    #[error("pre-delete hook failed: {0}")]
    HookFailed(String),
}

impl WorktreeDeleteRefusal {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::WorktreeChanged { .. } => WORKTREE_CHANGED_CODE,
            Self::VerificationTimedOut { .. } => "checkout_verification_timed_out",
            Self::HookFailed(_) => "pre_delete_hook_failed",
        }
    }
}

/// Worktree deletion request carrying an optional `expected_checkout_id` TOCTOU guard.
#[derive(Debug, Clone)]
pub struct CheckedDeleteRequest {
    pub removal: RemovalInput,
    pub expected_checkout_id: Option<CheckoutId>,
}

impl CheckedDeleteRequest {
    pub fn new(removal: RemovalInput, expected_checkout_id: Option<CheckoutId>) -> Self {
        Self {
            removal,
            expected_checkout_id,
        }
    }
}

/// Per-root lock table serializing `checkout_id` filesystem probes per root path.
static ROOT_PROBES: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Default::default);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MountBucket {
    Volume(goat2_engine_api::external_volume::Volume),
    Parent(PathBuf),
}

/// Per-mount/parent concurrency cap so many worktrees on one hung mount cannot starve healthy roots.
static MOUNT_PROBES: LazyLock<Mutex<HashMap<MountBucket, Arc<Semaphore>>>> =
    LazyLock::new(Default::default);

/// Global cap on in-flight blocking catalog `checkout_id` probes.
static CATALOG_PROBE_SLOTS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_CATALOG_PROBES)));

/// Reserved global cap on in-flight delete-verification `checkout_id` probes.
static DELETE_VERIFY_SLOTS: LazyLock<Arc<Semaphore>> =
    LazyLock::new(|| Arc::new(Semaphore::new(MAX_DELETE_VERIFY_PROBES)));

fn root_lock_key(path: &Path) -> PathBuf {
    let normalized = normalize(path);
    if cfg!(any(target_os = "macos", windows)) {
        PathBuf::from(normalized.to_string_lossy().to_lowercase())
    } else {
        normalized
    }
}

fn mount_bucket_key(path: &Path) -> MountBucket {
    let normalized = normalize(path);
    if let Some(volume) = goat2_engine_api::external_volume::volume_of(&normalized) {
        return MountBucket::Volume(volume);
    }
    let parent = normalized.parent().unwrap_or(&normalized);
    MountBucket::Parent(root_lock_key(parent))
}

fn root_mutex(key: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let mut map = ROOT_PROBES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if map.len() >= MAX_ROOT_LOCKS {
        map.retain(|_, mutex| Arc::strong_count(mutex) > 1);
    }
    map.entry(key.to_path_buf())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn mount_semaphore(key: MountBucket) -> Arc<Semaphore> {
    let mut map = MOUNT_PROBES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if map.len() >= MAX_ROOT_LOCKS {
        map.retain(|_, sem| Arc::strong_count(sem) > 1);
    }
    map.entry(key)
        .or_insert_with(|| Arc::new(Semaphore::new(MAX_PROBES_PER_MOUNT)))
        .clone()
}

/// Extract signed nanoseconds since `UNIX_EPOCH` from a modification timestamp.
fn modified_nanos(modified: SystemTime) -> i128 {
    match modified.duration_since(UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(err) => -i128::try_from(err.duration().as_nanos()).unwrap_or(i128::MAX),
    }
}

/// Read modification timestamp and platform file identity of `commondir` without following links.
#[cfg(unix)]
fn commondir_stat(path: &Path) -> Result<(i128, Option<(u64, u64)>), CheckoutIdProbeError> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            CheckoutIdProbeError::NotLinkedWorktree
        } else {
            CheckoutIdProbeError::Io(e.to_string())
        }
    })?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return Err(CheckoutIdProbeError::NotLinkedWorktree);
    }
    let modified = meta
        .modified()
        .map_err(|e| CheckoutIdProbeError::Io(e.to_string()))?;
    Ok((modified_nanos(modified), Some((meta.dev(), meta.ino()))))
}

/// Read modification timestamp and Windows file identity (`GetFileInformationByHandle`) of
/// `commondir` without following reparse points.
#[cfg(windows)]
fn commondir_stat(path: &Path) -> Result<(i128, Option<(u64, u64)>), CheckoutIdProbeError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                CheckoutIdProbeError::NotLinkedWorktree
            } else {
                CheckoutIdProbeError::Io(e.to_string())
            }
        })?;
    let meta = file
        .metadata()
        .map_err(|e| CheckoutIdProbeError::Io(e.to_string()))?;
    if !meta.is_file() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(CheckoutIdProbeError::NotLinkedWorktree);
    }
    let modified = meta
        .modified()
        .map_err(|e| CheckoutIdProbeError::Io(e.to_string()))?;
    let file_id = super::managed_record::windows_file_id(&file)
        .ok()
        .map(|(vol, index)| (u64::from(vol), index));
    Ok((modified_nanos(modified), file_id))
}

#[cfg(not(any(unix, windows)))]
fn commondir_stat(path: &Path) -> Result<(i128, Option<(u64, u64)>), CheckoutIdProbeError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            CheckoutIdProbeError::NotLinkedWorktree
        } else {
            CheckoutIdProbeError::Io(e.to_string())
        }
    })?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return Err(CheckoutIdProbeError::NotLinkedWorktree);
    }
    let modified = meta
        .modified()
        .map_err(|e| CheckoutIdProbeError::Io(e.to_string()))?;
    Ok((modified_nanos(modified), None))
}

fn format_checkout_id(mtime_ns: i128, file_id: Option<(u64, u64)>) -> CheckoutId {
    match file_id {
        Some((dev, ino)) => CheckoutId(format!("v1:{mtime_ns}:{dev}:{ino}")),
        None => CheckoutId(format!("v1:{mtime_ns}")),
    }
}

/// Synchronously derive the creation-unique [`CheckoutId`] of a linked worktree from its admin
/// `commondir` file. Returns [`CheckoutIdProbeError::NotLinkedWorktree`] for main checkouts,
/// symlinks, or folders without a valid `<common>/worktrees/<name>/commondir` file.
pub fn derive_checkout_id_sync(worktree_path: &Path) -> Result<CheckoutId, CheckoutIdProbeError> {
    #[cfg(any(test, feature = "test-support"))]
    test_hooks::maybe_block(worktree_path);

    let wt_meta = std::fs::symlink_metadata(worktree_path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            CheckoutIdProbeError::NotLinkedWorktree
        } else {
            CheckoutIdProbeError::Io(e.to_string())
        }
    })?;
    if !wt_meta.is_dir() || wt_meta.file_type().is_symlink() {
        return Err(CheckoutIdProbeError::NotLinkedWorktree);
    }

    let gitfile = worktree_path.join(".git");
    let gitfile_meta = std::fs::symlink_metadata(&gitfile).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            CheckoutIdProbeError::NotLinkedWorktree
        } else {
            CheckoutIdProbeError::Io(e.to_string())
        }
    })?;
    // A main checkout has a `.git` directory; only linked worktrees carry a `.git` link file.
    if !gitfile_meta.file_type().is_file() || gitfile_meta.file_type().is_symlink() {
        return Err(CheckoutIdProbeError::NotLinkedWorktree);
    }

    let contents = super::git_link_file::read(&gitfile)
        .map_err(|e| CheckoutIdProbeError::Io(e.to_string()))?;
    let raw_gitdir = contents
        .lines()
        .next()
        .map(str::trim)
        .and_then(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or(CheckoutIdProbeError::NotLinkedWorktree)?;

    let raw_admin = worktree_path.join(raw_gitdir);
    let admin_meta = std::fs::symlink_metadata(&raw_admin).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            CheckoutIdProbeError::NotLinkedWorktree
        } else {
            CheckoutIdProbeError::Io(e.to_string())
        }
    })?;
    if !admin_meta.is_dir() || admin_meta.file_type().is_symlink() {
        return Err(CheckoutIdProbeError::NotLinkedWorktree);
    }

    let admin_dir =
        std::fs::canonicalize(&raw_admin).map_err(|e| CheckoutIdProbeError::Io(e.to_string()))?;
    let is_linked_admin = admin_dir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "worktrees");
    if !is_linked_admin {
        return Err(CheckoutIdProbeError::NotLinkedWorktree);
    }

    let commondir_path = admin_dir.join("commondir");
    let (mtime_ns, file_id) = commondir_stat(&commondir_path)?;
    Ok(format_checkout_id(mtime_ns, file_id))
}

/// Probe `worktree_path`'s `checkout_id`, serialized per root and bounded by `kind.deadline()`
/// (500ms for [`CheckoutIdProbeKind::Catalog`], 3,000ms for [`CheckoutIdProbeKind::DeleteVerify`]).
pub async fn probe_checkout_id(
    worktree_path: &Path,
    kind: CheckoutIdProbeKind,
) -> Result<CheckoutId, CheckoutIdProbeError> {
    if kind == CheckoutIdProbeKind::Catalog && super::fs_gate::is_not_responding(worktree_path) {
        return Err(CheckoutIdProbeError::NotResponding);
    }
    probe_checkout_id_inner(worktree_path, kind, kind.deadline()).await
}

/// Best-effort catalog `checkout_id` lookup (500ms strict deadline; skipped for main/missing).
pub async fn catalog_checkout_id(
    worktree_path: &Path,
    main: bool,
    missing: bool,
) -> Option<String> {
    if main || missing {
        return None;
    }
    probe_checkout_id(worktree_path, CheckoutIdProbeKind::Catalog)
        .await
        .ok()
        .map(CheckoutId::into_inner)
}

/// Bounded catalog entry probe: resolves canonical key, missing status, and linked `checkout_id`
/// inside a single serialized blocking probe bounded by [`CATALOG_PROBE_DEADLINE`] (500ms) so a
/// newly hung mount can never stall workspace listing.
pub(super) async fn catalog_entry_probe(
    path: &Path,
    main: bool,
) -> (PathBuf, bool, Option<String>) {
    if super::fs_gate::is_not_responding(path) {
        return (path.to_path_buf(), false, None);
    }
    let deadline = tokio::time::Instant::now() + CATALOG_PROBE_DEADLINE;
    let key = root_lock_key(path);
    let mutex = root_mutex(&key);
    let Ok(root_guard) = tokio::time::timeout_at(deadline, mutex.lock_owned()).await else {
        return (path.to_path_buf(), false, None);
    };
    let mount_sem = mount_semaphore(mount_bucket_key(path));
    let Ok(Ok(mount_slot)) = tokio::time::timeout_at(deadline, mount_sem.acquire_owned()).await
    else {
        return (path.to_path_buf(), false, None);
    };
    let Ok(Ok(global_slot)) =
        tokio::time::timeout_at(deadline, Arc::clone(&CATALOG_PROBE_SLOTS).acquire_owned()).await
    else {
        return (path.to_path_buf(), false, None);
    };
    let owned_path = path.to_path_buf();
    let task = tokio::task::spawn_blocking(move || {
        let _root_guard = root_guard;
        let _mount_slot = mount_slot;
        let _global_slot = global_slot;
        let real_key = super::inventory_core::real(&owned_path);
        let missing = matches!(owned_path.try_exists(), Ok(false));
        let checkout_id = if main || missing {
            None
        } else {
            derive_checkout_id_sync(&owned_path)
                .ok()
                .map(CheckoutId::into_inner)
        };
        (real_key, missing, checkout_id)
    });
    match tokio::time::timeout_at(deadline, task).await {
        Ok(Ok(result)) => result,
        _ => (path.to_path_buf(), false, None),
    }
}

/// Probe `worktree_path`'s `checkout_id`, serialized per root with an explicit wall-clock deadline.
pub async fn probe_checkout_id_with_deadline(
    worktree_path: &Path,
    deadline_duration: Duration,
) -> Result<CheckoutId, CheckoutIdProbeError> {
    probe_checkout_id_inner(
        worktree_path,
        CheckoutIdProbeKind::Catalog,
        deadline_duration,
    )
    .await
}

async fn probe_checkout_id_inner(
    worktree_path: &Path,
    kind: CheckoutIdProbeKind,
    deadline_duration: Duration,
) -> Result<CheckoutId, CheckoutIdProbeError> {
    let deadline_ms = u64::try_from(deadline_duration.as_millis()).unwrap_or(u64::MAX);
    let deadline = tokio::time::Instant::now() + deadline_duration;
    let key = root_lock_key(worktree_path);
    let mutex = root_mutex(&key);

    // Serialize per root; if an earlier probe on this root is wedged on a hung mount, later
    // callers time out cleanly here without spawning additional blocking threads onto that mount.
    let root_guard = match tokio::time::timeout_at(deadline, mutex.lock_owned()).await {
        Ok(guard) => guard,
        Err(_) => return Err(CheckoutIdProbeError::TimedOut { deadline_ms }),
    };

    let mount_sem = mount_semaphore(mount_bucket_key(worktree_path));
    let mount_slot = match tokio::time::timeout_at(deadline, mount_sem.acquire_owned()).await {
        Ok(Ok(permit)) => permit,
        _ => return Err(CheckoutIdProbeError::TimedOut { deadline_ms }),
    };

    let pool = match kind {
        CheckoutIdProbeKind::Catalog => Arc::clone(&CATALOG_PROBE_SLOTS),
        CheckoutIdProbeKind::DeleteVerify => Arc::clone(&DELETE_VERIFY_SLOTS),
    };
    let global_slot = match tokio::time::timeout_at(deadline, pool.acquire_owned()).await {
        Ok(Ok(permit)) => permit,
        _ => return Err(CheckoutIdProbeError::TimedOut { deadline_ms }),
    };

    let owned_path = worktree_path.to_path_buf();
    let task = tokio::task::spawn_blocking(move || {
        // Hold all guards until the filesystem syscall finishes so hung mounts cannot pile up
        // concurrent probes against the same root or exhaust capacity for healthy roots.
        let _root_guard = root_guard;
        let _mount_slot = mount_slot;
        let _global_slot = global_slot;
        derive_checkout_id_sync(&owned_path)
    });

    match tokio::time::timeout_at(deadline, task).await {
        Ok(Ok(result)) => result,
        Ok(Err(join_err)) => Err(CheckoutIdProbeError::Io(join_err.to_string())),
        Err(_) => Err(CheckoutIdProbeError::TimedOut { deadline_ms }),
    }
}

/// Verify that `worktree_path`'s live `checkout_id` matches `expected` within the delete
/// verification deadline (3,000ms), failing closed with a typed `worktree_changed` refusal on
/// any identity mismatch or missing/replaced worktree.
pub async fn verify_checkout_id(
    worktree_path: &Path,
    expected: &CheckoutId,
    phase: VerificationPhase,
) -> Result<(), WorktreeDeleteRefusal> {
    verify_checkout_id_with_deadline(worktree_path, expected, phase, DELETE_VERIFY_DEADLINE).await
}

pub async fn verify_checkout_id_with_deadline(
    worktree_path: &Path,
    expected: &CheckoutId,
    phase: VerificationPhase,
    deadline: Duration,
) -> Result<(), WorktreeDeleteRefusal> {
    match probe_checkout_id_inner(worktree_path, CheckoutIdProbeKind::DeleteVerify, deadline).await
    {
        Ok(actual) if actual == *expected => Ok(()),
        Ok(actual) => Err(WorktreeDeleteRefusal::WorktreeChanged {
            expected: expected.clone(),
            actual: Some(actual.clone()),
            phase,
            reason: format!(
                "Refused to remove {}: worktree identity changed (expected {}, found {}).",
                worktree_path.display(),
                expected,
                actual
            ),
        }),
        Err(CheckoutIdProbeError::TimedOut { deadline_ms }) => {
            Err(WorktreeDeleteRefusal::VerificationTimedOut {
                phase,
                deadline_ms,
                reason: format!(
                    "Refused to remove {}: checkout identity check timed out after {deadline_ms}ms.",
                    worktree_path.display()
                ),
            })
        }
        Err(CheckoutIdProbeError::NotResponding) => {
            Err(WorktreeDeleteRefusal::VerificationTimedOut {
                phase,
                deadline_ms: u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX),
                reason: format!(
                    "Refused to remove {}: mount is not responding during checkout verification.",
                    worktree_path.display()
                ),
            })
        }
        Err(CheckoutIdProbeError::NotLinkedWorktree | CheckoutIdProbeError::Io(_)) => {
            Err(WorktreeDeleteRefusal::WorktreeChanged {
                expected: expected.clone(),
                actual: None,
                phase,
                reason: format!(
                    "Refused to remove {}: worktree is no longer the expected linked checkout ({expected}).",
                    worktree_path.display()
                ),
            })
        }
    }
}

/// Remove a worktree with TOCTOU `expected_checkout_id` verification BOTH before and after
/// executing `pre_delete_hooks` (archive/cleanup hooks), plus a final lease-held recheck right
/// before moving the folder aside.
pub async fn remove_checked<H, HFut, F, FFut>(
    git: &Git,
    store: &SnapshotStore,
    request: &CheckedDeleteRequest,
    handles: Option<&OpenHandles>,
    pre_delete_hooks: H,
    still_free: F,
) -> Result<RemovalOutcome, WorktreeDeleteRefusal>
where
    H: FnOnce() -> HFut,
    HFut: std::future::Future<Output = Result<(), String>>,
    F: FnOnce() -> FFut,
    FFut: std::future::Future<Output = Option<String>>,
{
    let worktree_path = request.removal.worktree_path.clone();
    if let Some(expected) = request.expected_checkout_id.as_ref() {
        verify_checkout_id(&worktree_path, expected, VerificationPhase::BeforeHooks).await?;
    }

    pre_delete_hooks()
        .await
        .map_err(WorktreeDeleteRefusal::HookFailed)?;

    if let Some(expected) = request.expected_checkout_id.as_ref() {
        verify_checkout_id(&worktree_path, expected, VerificationPhase::AfterHooks).await?;
    }

    let expected_for_lease = request.expected_checkout_id.clone();
    let path_for_lease = worktree_path.clone();
    let outcome = remove(git, store, &request.removal, handles, async move || {
        if let Some(expected) = expected_for_lease.as_ref()
            && let Err(refusal) =
                verify_checkout_id(&path_for_lease, expected, VerificationPhase::BeforeMove).await
        {
            return Some(match refusal {
                WorktreeDeleteRefusal::VerificationTimedOut { reason, .. } => {
                    format!("{LEASE_CHECKOUT_TIMEOUT_PREFIX}{reason}")
                }
                other => format!("{LEASE_CHECKOUT_MISMATCH_PREFIX}{other}"),
            });
        }
        still_free().await
    })
    .await;

    if let RemovalOutcome::Kept { ref reason } = outcome {
        if let Some(detail) = reason.strip_prefix(LEASE_CHECKOUT_TIMEOUT_PREFIX) {
            return Err(WorktreeDeleteRefusal::VerificationTimedOut {
                phase: VerificationPhase::BeforeMove,
                deadline_ms: u64::try_from(DELETE_VERIFY_DEADLINE.as_millis()).unwrap_or(u64::MAX),
                reason: detail.to_owned(),
            });
        }
        if let Some(detail) = reason.strip_prefix(LEASE_CHECKOUT_MISMATCH_PREFIX)
            && let Some(expected) = request.expected_checkout_id.clone()
        {
            return Err(WorktreeDeleteRefusal::WorktreeChanged {
                expected,
                actual: probe_checkout_id(&worktree_path, CheckoutIdProbeKind::DeleteVerify)
                    .await
                    .ok(),
                phase: VerificationPhase::BeforeMove,
                reason: detail.to_owned(),
            });
        }
    }

    Ok(outcome)
}

/// Test hooks for deterministically simulating hung mounts during `checkout_id` probes.
#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct HangState {
        released: bool,
        entered: usize,
    }

    type Shared = Arc<(Mutex<HangState>, Condvar)>;

    fn hangs() -> &'static Mutex<Vec<(PathBuf, Shared)>> {
        static HANGS: OnceLock<Mutex<Vec<(PathBuf, Shared)>>> = OnceLock::new();
        HANGS.get_or_init(Default::default)
    }

    pub struct HungMount {
        prefix: PathBuf,
        shared: Shared,
    }

    /// Block all `checkout_id` probes under `prefix` until `release()` or drop.
    pub fn hang(prefix: &Path) -> HungMount {
        let shared: Shared = Arc::new((Mutex::new(HangState::default()), Condvar::new()));
        hangs()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((prefix.to_path_buf(), Arc::clone(&shared)));
        HungMount {
            prefix: prefix.to_path_buf(),
            shared,
        }
    }

    impl HungMount {
        pub fn wait_entered(&self, count: usize, timeout: Duration) -> bool {
            let (lock, cvar) = &*self.shared;
            let mut state = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let deadline = Instant::now() + timeout;
            while state.entered < count {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let (next, _) = cvar
                    .wait_timeout(state, rem)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state = next;
            }
            true
        }

        pub fn entered_count(&self) -> usize {
            self.shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entered
        }

        pub fn release(&self) {
            let (lock, cvar) = &*self.shared;
            let mut state = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.released = true;
            cvar.notify_all();
        }
    }

    impl Drop for HungMount {
        fn drop(&mut self) {
            self.release();
            let mut list = hangs()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(idx) = list
                .iter()
                .rposition(|(p, s)| p == &self.prefix && Arc::ptr_eq(s, &self.shared))
            {
                list.remove(idx);
            }
        }
    }

    pub(super) fn maybe_block(path: &Path) {
        let shared = hangs()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .rev()
            .find(|(prefix, _)| path.starts_with(prefix))
            .map(|(_, s)| Arc::clone(s));
        let Some(shared) = shared else {
            return;
        };
        let (lock, cvar) = &*shared;
        let mut state = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.entered += 1;
        cvar.notify_all();
        while !state.released {
            state = cvar
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}
