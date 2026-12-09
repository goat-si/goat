//! Recursive filesystem watcher for `<dataDir>/memory/` with 750ms debouncing,
//! content SHA-256 reconciliation, Obsidian/VSCode atomic-rename support, and
//! 5-minute external-edit history autosave coalescing.

pub use goat2_contracts::limits::{
    MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS, MEMORY_WATCHER_DEBOUNCE_MS,
};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::Flag;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

/// Internal/editor directory components that must never be walked or reconciled.
const IGNORED_DIR_COMPONENTS: &[&str] = &[
    ".index",
    ".sync",
    ".history",
    ".dream",
    ".obsidian",
    ".trash",
    ".git",
];

/// Temporary/sync-placeholder filename suffixes ignored by the memory watcher.
const IGNORED_FILE_SUFFIXES: &[&str] = &[".swp", ".swo", ".tmp", ".part", ".icloud"];

/// Returns `true` if a single directory name under `<memory_root>` must be skipped.
fn should_ignore_dir_component(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    IGNORED_DIR_COMPONENTS.contains(&lower.as_str()) || name.starts_with('.')
}

/// Returns `true` if a memory-root-relative path must be ignored by the external watcher.
///
/// Ignores:
/// - Empty paths or paths containing `..`, root, or prefix components.
/// - Any path with a component matching `.index`, `.sync`, `.history`, `.dream`, `.obsidian`,
///   `.trash`, `.git` (or any hidden dot-prefixed component).
/// - Files whose filename ends with `.swp`, `.swo`, `.tmp`, `.part`, `.icloud`.
/// - Files whose filename starts with `~$` or `.`.
/// - Files whose filename contains ` (conflicted copy` (case-insensitive).
/// - Files whose filename starts with `Untitled` (case-insensitive) and ends with `.md`.
/// - Non-Markdown files (only `.md` files are tracked; internal `.jsonl` files such as
///   `forgotten.jsonl` are ignored).
pub fn should_ignore_memory_rel_path(rel: &Path) -> bool {
    let mut normals: Vec<String> = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(os) => {
                let s = os.to_string_lossy();
                if s.is_empty() {
                    return true;
                }
                normals.push(s.into_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return true,
        }
    }

    let Some((file_name, parent_components)) = normals.split_last() else {
        return true;
    };

    for dir in parent_components {
        if should_ignore_dir_component(dir) {
            return true;
        }
    }

    if should_ignore_dir_component(file_name) {
        return true;
    }

    if file_name.starts_with("~$") || file_name.starts_with('.') {
        return true;
    }

    let lower = file_name.to_ascii_lowercase();
    if IGNORED_FILE_SUFFIXES.iter().any(|suf| lower.ends_with(suf)) {
        return true;
    }

    if lower.contains(" (conflicted copy") {
        return true;
    }

    if lower.starts_with("untitled") && lower.ends_with(".md") {
        return true;
    }

    // Track Markdown files only; ignore internal `.jsonl` and arbitrary non-Markdown files.
    !lower.ends_with(".md")
}

/// Normalizes CRLF and stray CR line endings to LF.
pub fn normalize_lf(content: &str) -> String {
    if !content.contains('\r') {
        return content.to_owned();
    }
    content.replace("\r\n", "\n").replace('\r', "\n")
}

/// Computes lowercase hex SHA-256 of LF-normalized UTF-8 content.
pub fn sha256_lf_hex(content: &str) -> String {
    let normalized = normalize_lf(content);
    let digest = Sha256::digest(normalized.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Normalizes a relative path into `/` separators with Unicode NFC normalization.
fn normalize_rel_path(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(os) => {
                let s = os.to_str()?;
                let nfc: String = s.nfc().collect();
                parts.push(nfc);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Normalizes a caller-supplied logical relative path string (`/` separators, Unicode NFC).
fn normalize_rel_path_str(rel_path: &str) -> Option<String> {
    let unified = rel_path.replace('\\', "/");
    let trimmed = unified.trim_start_matches('/');
    normalize_rel_path(Path::new(trimmed))
}

#[derive(Debug, Clone)]
struct TrackedFile {
    sha256: String,
    last_snapshot_at: Option<Instant>,
}

/// Short-lived suppression record bridging internal `MemoryService` notifications and OS fs I/O
/// when a notification arrives slightly before a disk write/remove lands or during a debounce window.
#[derive(Debug, Clone)]
enum PendingInternalOp {
    Write {
        previous_sha256: Option<String>,
        expires_at: Instant,
    },
    Remove {
        previous_sha256: Option<String>,
        expires_at: Instant,
    },
}

impl PendingInternalOp {
    fn expires_at(&self) -> Instant {
        match self {
            Self::Write { expires_at, .. } | Self::Remove { expires_at, .. } => *expires_at,
        }
    }
}

/// A real external content change detected after content SHA-256 reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalMemoryChange {
    /// A tracked `.md` file was externally created or its LF-normalized content SHA-256 changed.
    Modified {
        path: String,
        sha256: String,
        content: String,
        record_history_snapshot: bool,
    },
    /// A previously tracked `.md` file was externally removed.
    Removed { path: String },
}

/// Content-SHA-256 reconciler for `<dataDir>/memory/`.
///
/// Compares the on-disk Markdown tree against the last known SHA-256 map so atomic-rename saves
/// (Obsidian, VSCode) are detected reliably, unchanged touches produce zero churn, internal
/// `MemoryService` writes are suppressed, and rapid external edits coalesce `.history/` snapshots
/// to at most one per `history_coalesce` window per page.
#[derive(Debug)]
pub struct MemoryFsReconciler {
    memory_root: PathBuf,
    history_coalesce: Duration,
    suppression_window: Duration,
    tracked: HashMap<String, TrackedFile>,
    pending_internal: HashMap<String, PendingInternalOp>,
    in_flight_internal_ops: usize,
    deferred_reconcile: bool,
}

impl MemoryFsReconciler {
    /// Creates a new empty reconciler for `memory_root` with the given history coalesce window.
    pub fn new(memory_root: PathBuf, history_coalesce: Duration) -> Self {
        Self {
            memory_root,
            history_coalesce,
            suppression_window: Duration::from_millis(MEMORY_WATCHER_DEBOUNCE_MS.saturating_mul(2)),
            tracked: HashMap::new(),
            pending_internal: HashMap::new(),
            in_flight_internal_ops: 0,
            deferred_reconcile: false,
        }
    }

    /// Overrides the internal-operation suppression window (used by [`spawn_memory_watcher`] to
    /// match the configured debounce window).
    pub fn with_suppression_window(mut self, window: Duration) -> Self {
        self.suppression_window = window;
        self
    }

    /// Creates a reconciler using [`MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS`].
    pub fn with_default_coalesce(memory_root: PathBuf) -> Self {
        Self::new(
            memory_root,
            Duration::from_secs(MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS),
        )
    }

    /// Root directory being reconciled.
    pub fn memory_root(&self) -> &Path {
        &self.memory_root
    }

    /// Number of currently tracked Markdown files.
    pub fn tracked_len(&self) -> usize {
        self.tracked.len()
    }

    /// Last tracked LF-normalized SHA-256 for `rel_path`, if present.
    pub fn tracked_sha256(&self, rel_path: &str) -> Option<&str> {
        let norm = normalize_rel_path_str(rel_path)?;
        self.tracked.get(&norm).map(|t| t.sha256.as_str())
    }

    /// Walks `<memory_root>`, skipping symlinks and ignored paths, and seeds the tracked map with
    /// LF-normalized SHA-256 hashes of every non-ignored `.md` file.
    pub fn seed_from_disk(&mut self) -> io::Result<usize> {
        let disk = scan_memory_tree(&self.memory_root)?;
        self.tracked.clear();
        self.pending_internal.clear();
        for (path, (_, sha256)) in disk {
            self.tracked.insert(
                path,
                TrackedFile {
                    sha256,
                    last_snapshot_at: None,
                },
            );
        }
        Ok(self.tracked.len())
    }

    /// Records an internal write performed by `MemoryService` so the subsequent OS filesystem
    /// notification is not misclassified as an external edit.
    pub fn record_internal_write(&mut self, rel_path: &str, content: &str) {
        let Some(norm) = normalize_rel_path_str(rel_path) else {
            return;
        };
        if should_ignore_memory_rel_path(Path::new(&norm)) {
            return;
        }
        let sha256 = sha256_lf_hex(content);
        let previous_sha256 = self.tracked.get(&norm).map(|t| t.sha256.clone());
        if let Some(existing) = self.tracked.get_mut(&norm) {
            existing.sha256 = sha256;
        } else {
            self.tracked.insert(
                norm.clone(),
                TrackedFile {
                    sha256,
                    last_snapshot_at: None,
                },
            );
        }
        self.pending_internal.insert(
            norm,
            PendingInternalOp::Write {
                previous_sha256,
                expires_at: Instant::now() + self.suppression_window,
            },
        );
    }

    /// Records an internal removal performed by `MemoryService` so the subsequent OS filesystem
    /// notification is not misclassified as an external deletion.
    pub fn record_internal_remove(&mut self, rel_path: &str) {
        let Some(norm) = normalize_rel_path_str(rel_path) else {
            return;
        };
        let previous_sha256 = self.tracked.remove(&norm).map(|t| t.sha256);
        self.pending_internal.insert(
            norm,
            PendingInternalOp::Remove {
                previous_sha256,
                expires_at: Instant::now() + self.suppression_window,
            },
        );
    }

    /// Refreshes internal tracking for `rel_path` directly from its current on-disk state
    /// (recording an internal write when the file exists, or an internal removal when absent).
    ///
    /// Useful after multi-file internal mutations (Pen 2 remote sync, snapshot apply, forget, or
    /// retention pruning) where the caller has affected paths rather than in-memory file bodies.
    pub fn record_internal_sync_from_disk(&mut self, rel_path: &str) {
        let Some(norm) = normalize_rel_path_str(rel_path) else {
            return;
        };
        if should_ignore_memory_rel_path(Path::new(&norm)) {
            return;
        }
        match read_regular_file_no_symlinks(&self.memory_root, &norm) {
            Some(content) => self.record_internal_write(&norm, &content),
            None => self.record_internal_remove(&norm),
        }
    }

    /// Suppresses watcher self-echo for a batch of internally written/updated and removed paths
    /// (e.g. from `apply_remote_ops`, `apply_snapshot_chunk`, `forget`, or `prune_expired_episodic`).
    pub fn record_internal_batch(&mut self, written_paths: &[String], removed_paths: &[String]) {
        for path in removed_paths {
            self.record_internal_remove(path);
        }
        for path in written_paths {
            self.record_internal_sync_from_disk(path);
        }
    }

    /// Marks the start of an in-flight internal disk mutation so watcher reconciliation is
    /// deferred until the mutation finishes and updates tracked state post-I/O.
    pub fn begin_internal_mutation(&mut self) {
        self.in_flight_internal_ops = self.in_flight_internal_ops.saturating_add(1);
    }

    /// Marks the end of an in-flight internal disk mutation.
    ///
    /// Returns `true` when the last in-flight mutation finished and a watcher reconciliation was
    /// deferred while it was running (so the caller should reschedule an `FsDirty` reconcile).
    pub fn end_internal_mutation(&mut self) -> bool {
        self.in_flight_internal_ops = self.in_flight_internal_ops.saturating_sub(1);
        if self.in_flight_internal_ops == 0 && self.deferred_reconcile {
            self.deferred_reconcile = false;
            true
        } else {
            false
        }
    }

    /// Reconciles disk only when no internal mutations are currently in flight.
    ///
    /// If one or more internal mutations are active, records `deferred_reconcile = true` and
    /// returns an empty change list so the deferred reconcile runs once the last guard drops.
    pub fn reconcile_disk_if_idle(&mut self, now: Instant) -> Vec<ExternalMemoryChange> {
        if self.in_flight_internal_ops > 0 {
            self.deferred_reconcile = true;
            return Vec::new();
        }
        self.deferred_reconcile = false;
        self.reconcile_disk(now)
    }

    /// Updates tracked state directly after a durable internal write completed on disk, clearing
    /// any pending pre-I/O suppression entry without creating a new suppression window.
    pub fn record_post_io_write(&mut self, rel_path: &str, content: &str) {
        let Some(norm) = normalize_rel_path_str(rel_path) else {
            return;
        };
        if should_ignore_memory_rel_path(Path::new(&norm)) {
            return;
        }
        let sha256 = sha256_lf_hex(content);
        if let Some(existing) = self.tracked.get_mut(&norm) {
            existing.sha256 = sha256;
        } else {
            self.tracked.insert(
                norm.clone(),
                TrackedFile {
                    sha256,
                    last_snapshot_at: None,
                },
            );
        }
        self.pending_internal.remove(&norm);
    }

    /// Updates tracked state directly after a durable internal removal completed on disk,
    /// clearing any pending pre-I/O suppression entry without creating a new suppression window.
    pub fn record_post_io_remove(&mut self, rel_path: &str) {
        let Some(norm) = normalize_rel_path_str(rel_path) else {
            return;
        };
        self.tracked.remove(&norm);
        self.pending_internal.remove(&norm);
    }

    /// Syncs tracked state for `rel_path` directly from its durable on-disk bytes (or removes
    /// tracking if absent), without creating a `PendingInternalOp` window.
    pub fn record_post_io_sync_from_disk(&mut self, rel_path: &str) {
        let Some(norm) = normalize_rel_path_str(rel_path) else {
            return;
        };
        if should_ignore_memory_rel_path(Path::new(&norm)) {
            return;
        }
        match read_regular_file_no_symlinks(&self.memory_root, &norm) {
            Some(content) => self.record_post_io_write(&norm, &content),
            None => self.record_post_io_remove(&norm),
        }
    }

    /// Syncs tracked state for a batch of completed internal writes and removals directly from
    /// durable on-disk state.
    pub fn record_post_io_batch(&mut self, written_paths: &[String], removed_paths: &[String]) {
        for path in removed_paths {
            self.record_post_io_remove(path);
        }
        for path in written_paths {
            self.record_post_io_sync_from_disk(path);
        }
    }

    /// Walks `<memory_root>` (skipping symlinks & ignored paths) and compares content SHA-256
    /// hashes against the tracked map, returning all external modifications and removals.
    pub fn reconcile_disk(&mut self, now: Instant) -> Vec<ExternalMemoryChange> {
        let Ok(disk) = scan_memory_tree(&self.memory_root) else {
            return Vec::new();
        };

        self.pending_internal
            .retain(|_, pending| now < pending.expires_at());

        let mut changes = Vec::new();

        for (path, (content, sha256)) in &disk {
            let unchanged = self
                .tracked
                .get(path)
                .is_some_and(|prev| prev.sha256 == *sha256);
            if unchanged {
                self.pending_internal.remove(path);
                continue;
            }

            // If an internal notification arrived just before the OS I/O completed, suppress
            // emitting a spurious diff while disk still holds the exact previous content.
            if let Some(pending) = self.pending_internal.get(path) {
                let matches_pre_io_state = match pending {
                    PendingInternalOp::Remove {
                        previous_sha256: Some(prev),
                        ..
                    }
                    | PendingInternalOp::Write {
                        previous_sha256: Some(prev),
                        ..
                    } => prev == sha256,
                    _ => false,
                };
                if matches_pre_io_state {
                    continue;
                }
            }
            self.pending_internal.remove(path);

            let last_snap = self.tracked.get(path).and_then(|t| t.last_snapshot_at);
            let record_history_snapshot = match last_snap {
                None => true,
                Some(prev_at) => now.saturating_duration_since(prev_at) >= self.history_coalesce,
            };
            let next_snapshot_at = if record_history_snapshot {
                Some(now)
            } else {
                last_snap
            };

            self.tracked.insert(
                path.clone(),
                TrackedFile {
                    sha256: sha256.clone(),
                    last_snapshot_at: next_snapshot_at,
                },
            );
            changes.push(ExternalMemoryChange::Modified {
                path: path.clone(),
                sha256: sha256.clone(),
                content: content.clone(),
                record_history_snapshot,
            });
        }

        let mut removed_paths: Vec<String> = self
            .tracked
            .keys()
            .filter(|k| !disk.contains_key(*k))
            .cloned()
            .collect();
        removed_paths.sort();

        for path in removed_paths {
            // Suppress only if a brand-new internal file creation hasn't landed on disk yet.
            // If the file existed previously (`previous_sha256.is_some()`, e.g. a buggy caller
            // calling `notify_internal_write(path, "")` on a deleted file), emit `Removed`!
            if matches!(
                self.pending_internal.get(&path),
                Some(PendingInternalOp::Write {
                    previous_sha256: None,
                    ..
                })
            ) {
                continue;
            }
            // If macOS iCloud Drive ("Optimize Storage") evicted the file, a `.<name>.icloud`
            // placeholder exists alongside it. Do not treat cloud eviction as an external delete
            // or propagate a destructive Pen 2 Delete op to peers.
            if has_icloud_eviction_placeholder(&self.memory_root, &path) {
                continue;
            }
            self.pending_internal.remove(&path);
            self.tracked.remove(&path);
            changes.push(ExternalMemoryChange::Removed { path });
        }

        // Clear confirmed internal removals once the file is gone from disk so any later external
        // re-creation with identical content is detected immediately.
        self.pending_internal.retain(|path, pending| {
            !matches!(pending, PendingInternalOp::Remove { .. }) || disk.contains_key(path)
        });

        changes
    }
}

/// Returns `true` when macOS iCloud Drive replaced `norm_rel` with a `.<filename>.icloud`
/// eviction placeholder in the same directory (symlink-safe).
fn has_icloud_eviction_placeholder(memory_root: &Path, norm_rel: &str) -> bool {
    let mut segments: Vec<&str> = norm_rel.split('/').collect();
    let Some(file_name) = segments.pop() else {
        return false;
    };
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return false;
    }
    let Ok(root_meta) = fs::symlink_metadata(memory_root) else {
        return false;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return false;
    }
    let mut dir = memory_root.to_path_buf();
    for seg in segments {
        if seg.is_empty() || seg == "." || seg == ".." {
            return false;
        }
        dir.push(seg);
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return false;
        }
    }
    let placeholder = dir.join(format!(".{file_name}.icloud"));
    fs::symlink_metadata(&placeholder).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
}

/// Reads a single regular UTF-8 file under `memory_root` without following any symlinks.
fn read_regular_file_no_symlinks(memory_root: &Path, norm_rel: &str) -> Option<String> {
    if let Ok(meta) = fs::symlink_metadata(memory_root) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
    } else {
        return None;
    }
    let mut cur = memory_root.to_path_buf();
    for segment in norm_rel.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        cur.push(segment);
        let meta = fs::symlink_metadata(&cur).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    let meta = fs::symlink_metadata(&cur).ok()?;
    if !meta.is_file() {
        return None;
    }
    fs::read_to_string(&cur).ok()
}

/// Walks `memory_root` skipping symlinks and ignored paths, returning deterministic
/// `rel_path -> (lf_content, sha256_hex)`.
fn scan_memory_tree(memory_root: &Path) -> io::Result<BTreeMap<String, (String, String)>> {
    let mut results = BTreeMap::new();
    match fs::symlink_metadata(memory_root) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Ok(results);
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(results),
        Err(err) => return Err(err),
    }

    let mut stack: Vec<(PathBuf, PathBuf)> = vec![(memory_root.to_path_buf(), PathBuf::new())];
    while let Some((abs_dir, rel_dir)) = stack.pop() {
        let entries = match fs::read_dir(&abs_dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };

        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let file_name = entry.file_name();
            let rel_path = rel_dir.join(&file_name);

            if file_type.is_dir() {
                let name_str = file_name.to_string_lossy();
                if should_ignore_dir_component(&name_str) {
                    continue;
                }
                stack.push((entry.path(), rel_path));
                continue;
            }

            if !file_type.is_file() {
                continue;
            }
            if should_ignore_memory_rel_path(&rel_path) {
                continue;
            }
            let Some(norm_rel) = normalize_rel_path(&rel_path) else {
                continue;
            };

            let raw = match fs::read_to_string(entry.path()) {
                Ok(text) => text,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) if err.kind() == io::ErrorKind::InvalidData => {
                    tracing::debug!(path = %norm_rel, "skipping non-UTF-8 memory file");
                    continue;
                }
                Err(err) => {
                    tracing::debug!(path = %norm_rel, error = %err, "failed to read memory file");
                    continue;
                }
            };
            let normalized = normalize_lf(&raw);
            let digest = Sha256::digest(normalized.as_bytes());
            let mut sha256 = String::with_capacity(64);
            for byte in digest {
                let _ = write!(&mut sha256, "{byte:02x}");
            }
            results.insert(norm_rel, (normalized, sha256));
        }
    }

    Ok(results)
}

/// Configuration for the live debounced recursive memory watcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryWatcherConfig {
    /// Quiet period after the last relevant OS event before reconciling disk.
    pub debounce: Duration,
    /// Minimum elapsed time between external-edit `.history/` snapshots for the same file.
    pub history_coalesce: Duration,
}

impl Default for MemoryWatcherConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(MEMORY_WATCHER_DEBOUNCE_MS),
            history_coalesce: Duration::from_secs(MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS),
        }
    }
}

enum WatcherMsg {
    FsDirty,
    Shutdown,
}

/// Returns `true` if a `notify::Event` could affect tracked Markdown files under `memory_root`.
fn is_relevant_fs_event(raw_root: &Path, canonical_root: &Path, event: &notify::Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    if event.flag() == Some(Flag::Rescan) || event.paths.is_empty() {
        return true;
    }

    for path in &event.paths {
        let rel = path
            .strip_prefix(canonical_root)
            .or_else(|_| path.strip_prefix(raw_root));
        let Ok(rel) = rel else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            return true;
        }

        let mut in_ignored_dir = false;
        let mut components: Vec<String> = Vec::new();
        for comp in rel.components() {
            if let Component::Normal(os) = comp {
                let s = os.to_string_lossy().into_owned();
                if should_ignore_dir_component(&s) {
                    in_ignored_dir = true;
                    break;
                }
                components.push(s);
            }
        }
        if in_ignored_dir {
            continue;
        }

        if !should_ignore_memory_rel_path(rel) {
            return true;
        }

        // Directory creations, renames, or removals can add/remove nested `.md` files even though
        // the directory path itself does not end with `.md`.
        if path.is_dir() {
            return true;
        }
        if matches!(
            event.kind,
            EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_))
        ) && let Some(last) = components.last()
            && !last.contains('.')
            && !last.starts_with("~$")
        {
            return true;
        }
    }

    false
}

/// Handle to a running recursive `<dataDir>/memory/` watcher.
///
/// Automatically shuts down the watcher thread and releases OS watches on drop.
pub struct MemoryWatcherHandle {
    reconciler: Arc<Mutex<MemoryFsReconciler>>,
    tx: Arc<Mutex<Option<mpsc::Sender<WatcherMsg>>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

/// RAII guard bracketing an internal `MemoryService` disk mutation.
///
/// While at least one guard is live, watcher reconciliation is deferred instead of racing
/// partial or in-flight disk I/O. Call `record_*` strictly AFTER durable disk I/O completes;
/// dropping the last guard triggers a deferred reconciliation if any FS event arrived in flight.
pub struct InternalMutationGuard {
    reconciler: Arc<Mutex<MemoryFsReconciler>>,
    tx: Arc<Mutex<Option<mpsc::Sender<WatcherMsg>>>>,
}

impl InternalMutationGuard {
    /// Records a completed durable internal write directly into tracked state.
    pub fn record_write(&self, rel_path: &str, content: &str) {
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_post_io_write(rel_path, content);
    }

    /// Records a completed durable internal removal directly into tracked state.
    pub fn record_remove(&self, rel_path: &str) {
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_post_io_remove(rel_path);
    }

    /// Syncs tracked state for `rel_path` directly from its durable on-disk state.
    pub fn record_sync_from_disk(&self, rel_path: &str) {
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_post_io_sync_from_disk(rel_path);
    }

    /// Syncs tracked state for a batch of completed internal writes and removals.
    pub fn record_batch(&self, written_paths: &[String], removed_paths: &[String]) {
        if written_paths.is_empty() && removed_paths.is_empty() {
            return;
        }
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_post_io_batch(written_paths, removed_paths);
    }
}

impl Drop for InternalMutationGuard {
    fn drop(&mut self) {
        let should_reschedule = {
            let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
            guard.end_internal_mutation()
        };
        if should_reschedule {
            let tx_guard = self.tx.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(tx) = tx_guard.as_ref() {
                let _ = tx.send(WatcherMsg::FsDirty);
            }
        }
    }
}

impl MemoryWatcherHandle {
    /// Begins a bracketed internal disk mutation, deferring watcher reconciliation until the
    /// returned [`InternalMutationGuard`] is dropped.
    pub fn begin_internal_mutation(&self) -> InternalMutationGuard {
        {
            let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
            guard.begin_internal_mutation();
        }
        InternalMutationGuard {
            reconciler: Arc::clone(&self.reconciler),
            tx: Arc::clone(&self.tx),
        }
    }

    /// Suppresses external-change emission for an internal write performed by `MemoryService`.
    pub fn notify_internal_write(&self, rel_path: &str, content: &str) {
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_internal_write(rel_path, content);
    }

    /// Suppresses external-change emission for an internal removal performed by `MemoryService`.
    pub fn notify_internal_remove(&self, rel_path: &str) {
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_internal_remove(rel_path);
    }

    /// Suppresses external-change emission for `rel_path` by syncing its current on-disk state
    /// (write if present, remove if absent).
    pub fn notify_internal_sync_from_disk(&self, rel_path: &str) {
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_internal_sync_from_disk(rel_path);
    }

    /// Suppresses external-change emission for a batch of internally written and removed paths
    /// (e.g. Pen 2 remote sync, snapshot apply, forget, or retention pruning).
    pub fn notify_internal_batch(&self, written_paths: &[String], removed_paths: &[String]) {
        if written_paths.is_empty() && removed_paths.is_empty() {
            return;
        }
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.record_internal_batch(written_paths, removed_paths);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn reconcile_now_for_test(&self) -> Vec<ExternalMemoryChange> {
        let mut guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.reconcile_disk_if_idle(Instant::now())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn tracked_sha256_for_test(&self, rel_path: &str) -> Option<String> {
        let guard = self.reconciler.lock().unwrap_or_else(|p| p.into_inner());
        guard.tracked_sha256(rel_path).map(str::to_owned)
    }

    /// Stops the live watcher and waits for its background debounce worker to exit.
    ///
    /// Safe to call multiple times.
    pub fn shutdown(&self) {
        let sender = {
            let mut tx_guard = self.tx.lock().unwrap_or_else(|p| p.into_inner());
            tx_guard.take()
        };
        if let Some(tx) = sender {
            let _ = tx.send(WatcherMsg::Shutdown);
        }
        let handle = {
            let mut worker_guard = self.worker.lock().unwrap_or_else(|p| p.into_inner());
            worker_guard.take()
        };
        if let Some(join) = handle
            && join.thread().id() != thread::current().id()
        {
            let _ = join.join();
        }
    }
}

impl Drop for MemoryWatcherHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Spawns a recursive `notify` filesystem watcher on `memory_root` with burst debouncing and
/// content SHA-256 reconciliation.
///
/// `on_changes` is invoked on the watcher worker thread whenever a debounced reconciliation detects
/// one or more real external modifications or removals.
pub fn spawn_memory_watcher(
    memory_root: PathBuf,
    config: MemoryWatcherConfig,
    on_changes: Arc<dyn Fn(Vec<ExternalMemoryChange>) + Send + Sync>,
) -> io::Result<MemoryWatcherHandle> {
    fs::create_dir_all(&memory_root)?;
    let canonical_root = fs::canonicalize(&memory_root).unwrap_or_else(|_| memory_root.clone());

    let (tx, rx) = mpsc::channel::<WatcherMsg>();
    let event_tx = tx.clone();
    let raw_root_for_cb = memory_root.clone();
    let canonical_root_for_cb = canonical_root.clone();

    let mut watcher: RecommendedWatcher =
        notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
            Ok(event) => {
                if is_relevant_fs_event(&raw_root_for_cb, &canonical_root_for_cb, &event) {
                    let _ = event_tx.send(WatcherMsg::FsDirty);
                }
            }
            Err(err) => {
                tracing::debug!(error = %err, "memory watcher received OS error; scheduling reconcile");
                let _ = event_tx.send(WatcherMsg::FsDirty);
            }
        })
        .map_err(io::Error::other)?;

    watcher
        .watch(&canonical_root, RecursiveMode::Recursive)
        .map_err(io::Error::other)?;

    let mut reconciler_inner = MemoryFsReconciler::new(canonical_root, config.history_coalesce)
        .with_suppression_window(
            config
                .debounce
                .saturating_mul(2)
                .max(Duration::from_millis(250)),
        );
    reconciler_inner.seed_from_disk()?;
    let reconciler = Arc::new(Mutex::new(reconciler_inner));
    let worker_reconciler = Arc::clone(&reconciler);
    let debounce = config.debounce;

    let worker = thread::Builder::new()
        .name("goat2-memory-watcher".to_owned())
        .spawn(move || {
            // Keep the OS watcher alive for the entire lifetime of the worker thread.
            let _watcher_guard = watcher;
            let mut deadline: Option<Instant> = None;

            loop {
                let msg = match deadline {
                    None => rx.recv().ok(),
                    Some(dl) => {
                        let now = Instant::now();
                        if now >= dl {
                            deadline = None;
                            let changes = {
                                let mut guard =
                                    worker_reconciler.lock().unwrap_or_else(|p| p.into_inner());
                                guard.reconcile_disk_if_idle(Instant::now())
                            };
                            if !changes.is_empty() {
                                on_changes(changes);
                            }
                            continue;
                        }
                        match rx.recv_timeout(dl.saturating_duration_since(now)) {
                            Ok(m) => Some(m),
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                deadline = None;
                                let changes = {
                                    let mut guard =
                                        worker_reconciler.lock().unwrap_or_else(|p| p.into_inner());
                                    guard.reconcile_disk_if_idle(Instant::now())
                                };
                                if !changes.is_empty() {
                                    on_changes(changes);
                                }
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => None,
                        }
                    }
                };

                match msg {
                    Some(WatcherMsg::FsDirty) => {
                        deadline = Some(Instant::now() + debounce);
                    }
                    Some(WatcherMsg::Shutdown) | None => break,
                }
            }
        })?;

    Ok(MemoryWatcherHandle {
        reconciler,
        tx: Arc::new(Mutex::new(Some(tx))),
        worker: Mutex::new(Some(worker)),
    })
}

#[cfg(test)]
mod tests;
