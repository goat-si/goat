//! Per-category host storage disk breakdown and TOCTOU-safe bounded cleanup.
//!
//! Provides a reusable service (`StorageBreakdownService`) that:
//! 1. Computes logical disk usage across four explicit host storage categories
//!    (`ThreadDbsWal`, `AttachmentsBlobs`, `ManagedWorktrees`, `ScratchCaches`) plus per-thread
//!    attribution, without following symlinks/reparse points or crossing mount boundaries.
//!    Sizes are logical file bytes (including shared clone blocks or hardlinks) and do not imply
//!    reclaimable filesystem blocks.
//! 2. Executes TOCTOU-safe, strictly bounded cleanup confined exclusively to managed scratch and
//!    cache sub-roots beneath `data_dir` (`tmp`, `temp`, `cache`, `caches`, `scratch`) or a
//!    validated external `cache_root` (`scratch`, `derived`, `cache`, `tmp`). Cleanup refuses
//!    symlinks/reparse points, mount escapes, active/locked thread artifacts (including live OS
//!    `flock` locks), and any target exceeding configured cumulative file/byte/entry/depth bounds.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

mod details;
#[cfg(not(unix))]
mod fallback;
#[cfg(unix)]
pub(crate) mod unix;
#[cfg(unix)]
pub(crate) mod unix_cleanup;

#[cfg(test)]
mod tests;

pub use details::DetailUsage;

/// Logical host storage category reported by [`StorageBreakdownService::disk_usage_breakdown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskUsageCategory {
    /// Thread logs/state (`threads/<id>/*` excluding `blobs/`) and root SQLite DB/WAL/SHM files.
    ThreadDbsWal,
    /// Shared attachments/blobs (`blobs/`, `assets/`) and per-thread `threads/<id>/blobs/`.
    AttachmentsBlobs,
    /// Host-managed git worktrees (`worktrees/`).
    ManagedWorktrees,
    /// Managed scratch and cache areas under `data_dir` and optional external `cache_root`.
    ScratchCaches,
}

impl DiskUsageCategory {
    pub const ALL: [Self; 4] = [
        Self::ThreadDbsWal,
        Self::AttachmentsBlobs,
        Self::ManagedWorktrees,
        Self::ScratchCaches,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ThreadDbsWal => "thread_dbs_wal",
            Self::AttachmentsBlobs => "attachments_blobs",
            Self::ManagedWorktrees => "managed_worktrees",
            Self::ScratchCaches => "scratch_caches",
        }
    }
}

/// Completion status of a bounded disk usage breakdown scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakdownStatus {
    Complete,
    Partial,
    Unsupported,
}

/// Per-category logical disk usage totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryDiskUsage {
    pub category: DiskUsageCategory,
    pub bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub skipped_symlinks: u64,
    pub skipped_cross_device: u64,
    pub truncated: bool,
}

impl CategoryDiskUsage {
    pub(crate) fn empty(category: DiskUsageCategory) -> Self {
        Self {
            category,
            bytes: 0,
            file_count: 0,
            dir_count: 0,
            skipped_symlinks: 0,
            skipped_cross_device: 0,
            truncated: false,
        }
    }
}

/// Per-thread breakdown separating DB/log/WAL bytes from thread attachment/blob bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDiskUsage {
    pub thread_id: String,
    pub db_wal_bytes: u64,
    pub blob_bytes: u64,
    pub total_bytes: u64,
    pub file_count: u64,
    pub is_active: bool,
}

/// Full per-category logical disk usage breakdown across host storage roots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskUsageBreakdown {
    pub data_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_root: Option<String>,
    pub status: BreakdownStatus,
    pub total_bytes: u64,
    pub total_files: u64,
    pub categories: BTreeMap<DiskUsageCategory, CategoryDiskUsage>,
    pub threads: BTreeMap<String, ThreadDiskUsage>,
    /// Named parts beside the categories; those with `inTotal` are already counted in one.
    #[serde(default)]
    pub details: BTreeMap<String, DetailUsage>,
    pub skipped_symlinks: u64,
    pub skipped_cross_device: u64,
    pub visited_entries: usize,
}

impl DiskUsageBreakdown {
    pub(crate) fn empty(
        data_dir: &Path,
        cache_root: Option<&Path>,
        status: BreakdownStatus,
    ) -> Self {
        let mut categories = BTreeMap::new();
        for cat in DiskUsageCategory::ALL {
            categories.insert(cat, CategoryDiskUsage::empty(cat));
        }
        Self {
            data_dir: data_dir.display().to_string(),
            cache_root: cache_root.map(|p| p.display().to_string()),
            status,
            total_bytes: 0,
            total_files: 0,
            categories,
            threads: BTreeMap::new(),
            details: BTreeMap::new(),
            skipped_symlinks: 0,
            skipped_cross_device: 0,
            visited_entries: 0,
        }
    }

    pub(crate) fn finalize_totals(&mut self) {
        self.total_bytes = self
            .categories
            .values()
            .map(|c| c.bytes)
            .fold(0, u64::saturating_add);
        self.total_files = self
            .categories
            .values()
            .map(|c| c.file_count)
            .fold(0, u64::saturating_add);
        self.skipped_symlinks = self
            .categories
            .values()
            .map(|c| c.skipped_symlinks)
            .fold(0, u64::saturating_add);
        self.skipped_cross_device = self
            .categories
            .values()
            .map(|c| c.skipped_cross_device)
            .fold(0, u64::saturating_add);
    }
}

/// Traversal safety bounds for read-only disk usage scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraversalLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_duration: Duration,
}

impl Default for TraversalLimits {
    fn default() -> Self {
        Self {
            max_entries: 500_000,
            max_depth: 32,
            max_duration: Duration::from_secs(15),
        }
    }
}

/// Confined root scope permitted for bounded cleanup targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupScope {
    /// Managed scratch/cache sub-roots beneath host `data_dir` (`tmp`, `temp`, `cache`, `caches`, `scratch`).
    DataDirScratch,
    /// Managed sub-roots beneath validated external `cache_root` (`scratch`, `derived`, `cache`, `tmp`).
    ManagedCacheRoot,
}

impl CleanupScope {
    pub(crate) fn allowed_subroots(self) -> &'static [&'static str] {
        match self {
            Self::DataDirScratch => &["tmp", "temp", "cache", "caches", "scratch"],
            Self::ManagedCacheRoot => &["scratch", "derived", "cache", "tmp"],
        }
    }
}

/// One bounded cleanup candidate expressed as a scope plus a relative path beneath a managed sub-root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupTarget {
    pub scope: CleanupScope,
    pub relative_path: PathBuf,
}

impl CleanupTarget {
    pub fn new(scope: CleanupScope, relative_path: impl Into<PathBuf>) -> Self {
        Self {
            scope,
            relative_path: relative_path.into(),
        }
    }
}

/// Cumulative safety caps enforced across all targets in a single [`StorageBreakdownService::bounded_cleanup`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupBounds {
    pub max_entries: usize,
    pub max_files: usize,
    pub max_bytes: u64,
    pub max_depth: usize,
}

impl Default for CleanupBounds {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            max_files: 5_000,
            max_bytes: 512 * 1024 * 1024,
            max_depth: 16,
        }
    }
}

/// Policy controlling bounded cleanup execution. Defaults to `dry_run: true`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupPolicy {
    pub dry_run: bool,
    pub bounds: CleanupBounds,
    /// Active thread identifiers whose matching scratch/cache entries must never be removed.
    pub active_thread_ids: BTreeSet<String>,
}

impl Default for CleanupPolicy {
    fn default() -> Self {
        Self {
            dry_run: true,
            bounds: CleanupBounds::default(),
            active_thread_ids: BTreeSet::new(),
        }
    }
}

/// Per-target outcome reported by [`StorageBreakdownService::bounded_cleanup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupOutcome {
    Previewed,
    Removed,
    SkippedMissing,
    SkippedDuplicate,
    SkippedBudgetExceeded,
    RefusedOutsideBoundary,
    RefusedSymlinkOrReparse,
    RefusedCrossDeviceOrMount,
    RefusedActiveOrLocked,
    RefusedUnsupportedPlatform,
    Failed,
}

/// Report entry for a single cleanup target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupItemReport {
    pub scope: CleanupScope,
    pub relative_path: String,
    pub outcome: CleanupOutcome,
    pub reason: String,
    pub bytes: u64,
    pub removed_files: usize,
    pub removed_dirs: usize,
}

/// Aggregate result of [`StorageBreakdownService::bounded_cleanup`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundedCleanupReport {
    pub dry_run: bool,
    pub freed_bytes: u64,
    pub removed_files: usize,
    pub removed_dirs: usize,
    pub items: Vec<CleanupItemReport>,
}

/// Reusable host storage inspection & TOCTOU-safe bounded cleanup service.
#[derive(Debug, Clone)]
pub struct StorageBreakdownService {
    data_dir: PathBuf,
    cache_root: Option<PathBuf>,
    home_dir: Option<PathBuf>,
}

impl StorageBreakdownService {
    pub fn new(data_dir: PathBuf, cache_root: Option<PathBuf>) -> Self {
        Self {
            data_dir,
            cache_root,
            home_dir: goat2_engine_api::home::host_home(),
        }
    }

    pub fn with_home_dir(
        data_dir: PathBuf,
        cache_root: Option<PathBuf>,
        home_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            data_dir,
            cache_root,
            home_dir,
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn cache_root(&self) -> Option<&Path> {
        self.cache_root.as_deref()
    }

    pub fn home_dir(&self) -> Option<&Path> {
        self.home_dir.as_deref()
    }

    /// Computes a read-only logical disk usage breakdown across host storage categories.
    pub fn disk_usage_breakdown(
        &self,
        limits: TraversalLimits,
        active_thread_ids: &BTreeSet<String>,
    ) -> DiskUsageBreakdown {
        let normalized_active = normalize_active_ids(active_thread_ids);
        #[cfg(unix)]
        let mut report = unix::scan_breakdown(self, limits, &normalized_active);
        #[cfg(not(unix))]
        let mut report = fallback::scan_breakdown(self, limits, &normalized_active);
        report.details = details::scan(&self.data_dir, limits);
        report
    }

    /// Runs TOCTOU-safe, strictly bounded cleanup over explicit targets beneath managed scratch/cache roots.
    pub fn bounded_cleanup(
        &self,
        targets: &[CleanupTarget],
        policy: &CleanupPolicy,
    ) -> BoundedCleanupReport {
        let normalized_active = normalize_active_ids(&policy.active_thread_ids);
        let mut items = Vec::with_capacity(targets.len());
        let mut seen_paths: Vec<(CleanupScope, Vec<String>)> = Vec::new();
        #[cfg(unix)]
        let mut remaining_entries = policy.bounds.max_entries;
        #[cfg(unix)]
        let mut remaining_files = policy.bounds.max_files;
        #[cfg(unix)]
        let mut remaining_bytes = policy.bounds.max_bytes;
        let mut freed_bytes = 0u64;
        let mut removed_files = 0usize;
        let mut removed_dirs = 0usize;

        for target in targets {
            let rel_display = target.relative_path.display().to_string();
            let parsed = match validate_relative_target(
                target.scope,
                &target.relative_path,
                &normalized_active,
            ) {
                Ok(parts) => parts,
                Err((outcome, reason)) => {
                    items.push(CleanupItemReport {
                        scope: target.scope,
                        relative_path: rel_display,
                        outcome,
                        reason,
                        bytes: 0,
                        removed_files: 0,
                        removed_dirs: 0,
                    });
                    continue;
                }
            };

            // Skip exact duplicates or descendants of an already-scheduled target in the same scope.
            if seen_paths
                .iter()
                .any(|(sc, prev)| *sc == target.scope && is_same_or_prefix(prev, &parsed))
            {
                items.push(CleanupItemReport {
                    scope: target.scope,
                    relative_path: rel_display,
                    outcome: CleanupOutcome::SkippedDuplicate,
                    reason: "target duplicates or is contained within an earlier cleanup target"
                        .to_owned(),
                    bytes: 0,
                    removed_files: 0,
                    removed_dirs: 0,
                });
                continue;
            }
            seen_paths.push((target.scope, parsed.clone()));

            #[cfg(unix)]
            let report = {
                let budget = RemainingBudget {
                    entries: remaining_entries,
                    files: remaining_files,
                    bytes: remaining_bytes,
                    max_depth: policy.bounds.max_depth,
                };
                unix_cleanup::cleanup_target(
                    self,
                    target.scope,
                    &rel_display,
                    &parsed,
                    policy.dry_run,
                    budget,
                    &normalized_active,
                )
            };
            #[cfg(not(unix))]
            let report = fallback::cleanup_target(target.scope, &rel_display);

            if matches!(
                report.outcome,
                CleanupOutcome::Removed | CleanupOutcome::Previewed
            ) {
                #[cfg(unix)]
                {
                    let consumed_entries = report.removed_files.saturating_add(report.removed_dirs);
                    remaining_entries = remaining_entries.saturating_sub(consumed_entries);
                    remaining_files = remaining_files.saturating_sub(report.removed_files);
                    remaining_bytes = remaining_bytes.saturating_sub(report.bytes);
                }
                if report.outcome == CleanupOutcome::Removed {
                    freed_bytes = freed_bytes.saturating_add(report.bytes);
                    removed_files = removed_files.saturating_add(report.removed_files);
                    removed_dirs = removed_dirs.saturating_add(report.removed_dirs);
                }
            }
            items.push(report);
        }

        BoundedCleanupReport {
            dry_run: policy.dry_run,
            freed_bytes,
            removed_files,
            removed_dirs,
            items,
        }
    }
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct RemainingBudget {
    pub entries: usize,
    pub files: usize,
    pub bytes: u64,
    pub max_depth: usize,
}

pub(crate) fn normalize_active_ids(active_ids: &BTreeSet<String>) -> BTreeSet<String> {
    active_ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

pub(crate) fn is_same_or_prefix(prefix: &[String], candidate: &[String]) -> bool {
    prefix.len() <= candidate.len() && candidate[..prefix.len()] == *prefix
}

pub(crate) fn is_valid_thread_id(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes[0] != b'.'
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(crate) fn is_root_db_or_wal_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "cards.sqlite"
            | "cards.sqlite-wal"
            | "cards.sqlite-shm"
            | "search.sqlite"
            | "search.sqlite-wal"
            | "search.sqlite-shm"
    ) || lower.ends_with(".sqlite")
        || lower.ends_with(".sqlite-wal")
        || lower.ends_with(".sqlite-shm")
        || lower.ends_with(".sqlite-journal")
        || lower.ends_with(".db")
        || lower.ends_with(".db-wal")
        || lower.ends_with(".db-shm")
        || lower.ends_with(".db-journal")
}

/// ASCII case-insensitive check for active/protected thread, database, WAL, lock, or quarantine artifacts.
pub(crate) fn is_protected_artifact_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "goat.jsonl" | "card.json" | ".lock" | "lock"
    ) {
        return true;
    }
    if lower.starts_with(".restore-")
        || lower.starts_with(".trash-")
        || lower.starts_with(".goat2-reclaim-")
        || lower.starts_with(".goat2-cleanup-")
        || lower.starts_with(".storage-clean-")
        || lower.starts_with(".storage-kept-")
    {
        return true;
    }
    lower.ends_with(".lock")
        || lower.ends_with(".pid")
        || lower.ends_with(".sqlite")
        || lower.ends_with(".sqlite-wal")
        || lower.ends_with(".sqlite-shm")
        || lower.ends_with(".sqlite-journal")
        || lower.ends_with(".db")
        || lower.ends_with(".db-wal")
        || lower.ends_with(".db-shm")
        || lower.ends_with(".db-journal")
        || lower.ends_with(".jsonl.zst")
}

/// Matches an exact path component (or exact filename stem before `.`) against normalized active thread IDs.
pub(crate) fn matches_active_thread_component(
    component: &str,
    normalized_active: &BTreeSet<String>,
) -> bool {
    if normalized_active.is_empty() {
        return false;
    }
    let lower = component.to_ascii_lowercase();
    if normalized_active.contains(&lower) {
        return true;
    }
    if let Some((stem, _)) = lower.split_once('.')
        && !stem.is_empty()
        && normalized_active.contains(stem)
    {
        return true;
    }
    false
}

/// Validates that `rel` is a clean relative path targeting a proper descendant beneath an allowed
/// managed sub-root of `scope`, with no traversal components or protected/active artifact names.
pub(crate) fn validate_relative_target(
    scope: CleanupScope,
    rel: &Path,
    normalized_active: &BTreeSet<String>,
) -> Result<Vec<String>, (CleanupOutcome, String)> {
    if rel.as_os_str().is_empty() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "cleanup target relative path cannot be empty".to_owned(),
        ));
    }
    if rel.is_absolute() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "cleanup target must be relative to its managed scope, not absolute".to_owned(),
        ));
    }

    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                let Some(s) = seg.to_str() else {
                    return Err((
                        CleanupOutcome::RefusedOutsideBoundary,
                        "cleanup target contains non-UTF-8 path component".to_owned(),
                    ));
                };
                if s.is_empty()
                    || s == "."
                    || s == ".."
                    || s.contains('/')
                    || s.contains('\\')
                    || s.contains('\0')
                {
                    return Err((
                        CleanupOutcome::RefusedOutsideBoundary,
                        "cleanup target contains disallowed path component".to_owned(),
                    ));
                }
                parts.push(s.to_owned());
            }
            Component::ParentDir
            | Component::CurDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err((
                    CleanupOutcome::RefusedOutsideBoundary,
                    "cleanup target cannot contain '.', '..', or root/prefix components".to_owned(),
                ));
            }
        }
    }

    let Some(subroot) = parts.first() else {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "cleanup target must name a managed sub-root and descendant".to_owned(),
        ));
    };
    if !scope.allowed_subroots().contains(&subroot.as_str()) {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            format!(
                "sub-root '{subroot}' is outside allowed cleanup sub-roots ({})",
                scope.allowed_subroots().join(", ")
            ),
        ));
    }
    if parts.len() < 2 {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            format!("refusing to delete managed sub-root '{subroot}' itself"),
        ));
    }

    for seg in &parts[1..] {
        if is_protected_artifact_name(seg) {
            return Err((
                CleanupOutcome::RefusedActiveOrLocked,
                format!("refusing protected thread/database/lock artifact '{seg}'"),
            ));
        }
        if matches_active_thread_component(seg, normalized_active) {
            return Err((
                CleanupOutcome::RefusedActiveOrLocked,
                format!("refusing artifact belonging to active thread '{seg}'"),
            ));
        }
    }

    Ok(parts)
}

/// Validates that an external `cache_root` is a non-symlink directory that does not overlap
/// `data_dir`, `HOME`, the filesystem root, or any `.goat2*` live data home.
#[cfg(unix)]
pub(crate) fn validate_external_cache_root(
    cache_root: &Path,
    data_dir: &Path,
    home_dir: Option<&Path>,
) -> Result<PathBuf, (CleanupOutcome, String)> {
    let meta = fs::symlink_metadata(cache_root).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            (
                CleanupOutcome::SkippedMissing,
                format!("cache root does not exist: {e}"),
            )
        } else {
            (
                CleanupOutcome::RefusedOutsideBoundary,
                format!("cannot inspect cache root: {e}"),
            )
        }
    })?;
    if is_symlink_or_reparse(&meta) {
        return Err((
            CleanupOutcome::RefusedSymlinkOrReparse,
            "cache root must not be a symlink or reparse point".to_owned(),
        ));
    }
    if !meta.is_dir() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "cache root must be a directory".to_owned(),
        ));
    }
    let canonical = fs::canonicalize(cache_root).map_err(|e| {
        (
            CleanupOutcome::RefusedOutsideBoundary,
            format!("cannot canonicalize cache root: {e}"),
        )
    })?;
    if canonical.parent().is_none() {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "refusing filesystem root as managed cache root".to_owned(),
        ));
    }
    let overlaps = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
    if let Ok(canon_data) = fs::canonicalize(data_dir)
        && overlaps(&canonical, &canon_data)
    {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "refusing cache root overlapping live host data_dir".to_owned(),
        ));
    }
    if overlaps(&canonical, data_dir) {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "refusing cache root overlapping live host data_dir".to_owned(),
        ));
    }
    if let Some(home) = home_dir {
        let canon_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        if canonical == canon_home || canon_home.starts_with(&canonical) {
            return Err((
                CleanupOutcome::RefusedOutsideBoundary,
                "refusing home or ancestor directory as managed cache root".to_owned(),
            ));
        }
        if let Ok(rel) = canonical.strip_prefix(&canon_home)
            && let Some(first) = rel.components().next()
            && first.as_os_str().to_string_lossy().starts_with(".goat2")
        {
            return Err((
                CleanupOutcome::RefusedOutsideBoundary,
                "refusing cache root inside ~/.goat2* live data home".to_owned(),
            ));
        }
    }
    if canonical
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(".goat2"))
        || canonical
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n.to_string_lossy().starts_with(".goat2"))
    {
        return Err((
            CleanupOutcome::RefusedOutsideBoundary,
            "refusing cache root inside a .goat2* data folder".to_owned(),
        ));
    }
    Ok(canonical)
}

#[cfg(windows)]
pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}
