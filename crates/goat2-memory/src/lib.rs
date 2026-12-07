//! GOAT 2 Markdown-first Memory Layer + Pen 2 Multi-Device Memory Sync Engine.
//!
//! Pure storage, indexing, search, forget, budget, and replication engine with no host/engine/UI
//! dependencies. Authoritative state lives in plain UTF-8 Markdown and JSONL files under `<root>`;
//! `.index/fts.sqlite` is delete-safe and rebuildable; `.sync/sync.sqlite` holds only bounded
//! replication state with anti-deadlock GC.

pub mod budget;
pub mod chunker;
pub mod context;
pub mod episodic;
pub mod forget;
pub mod history;
pub mod hlc;
pub mod index;
pub mod io;
pub mod labels;
pub mod lww;
#[cfg(feature = "semantic-onnx")]
pub mod onnx_backend;
pub mod parts;
pub mod paths;
pub mod search;
pub mod search_meta;
pub mod secrets;
pub mod semantic;
pub mod sync_db;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Days, NaiveDate, SecondsFormat, Utc};
use goat2_contracts::limits::{
    MEMORY_EPISODIC_SHARD_MAX_BYTES, MEMORY_FILES_HARD_BYTES, MEMORY_FILES_TARGET_BYTES,
    MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS, MEMORY_HISTORY_GLOBAL_MAX_BYTES,
    MEMORY_HISTORY_MAX_BYTES_PER_FILE, MEMORY_HISTORY_MAX_VERSIONS, MEMORY_L1_FILE_MAX_BYTES,
    MEMORY_PAGE_MAX_BYTES, MEMORY_SHRINK_GATE_MAX_DROP_PERCENT, MEMORY_SHRINK_GATE_MIN_BYTES,
    MEMORY_SYNC_SNAPSHOT_MAX_BYTES,
};
use goat2_contracts::{
    MemoryCompactResult, MemoryEditResult, MemoryEffectivePromptPreview, MemoryEpisodicRetention,
    MemoryFileDocument, MemoryFileEntry, MemoryFileKind, MemoryForgetResult, MemoryHistoryEntry,
    MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind, MemoryHlc, MemoryIndexState,
    MemoryOpKind, MemoryRebuildIndexResult, MemoryRememberResult, MemoryRevertResult, MemoryScope,
    MemorySearchResult, MemorySemanticStatus, MemorySnapshotFile, MemorySourceRef,
    MemorySourceResult, MemoryStatusSnapshot, MemorySyncOp, MemorySyncPeerState,
    MemoryVersionVector,
};
use thiserror::Error;
use uuid::Uuid;

use crate::budget::{BudgetLimits, build_budget_snapshot, check_file_write_budget};
use crate::chunker::chunk_markdown_doc;
use crate::context::{L1ContextV2Options, L1ContextV2Result};
use crate::episodic::{
    EpisodicRecord, append_record, is_pruned_stub, list_dates, merge_shard_lines,
    parse_shard_records, render_markdown_shard, render_merged_date,
};
use crate::forget::{
    BotPurgeScope, ForgetTombstone, ThreadPurgeScope, append_tombstone, check_anti_resurrection,
    is_superseded_by_whole_path_tombstone, merge_forgotten_lines,
    migrate_legacy_plaintext_tombstones, purge_files_and_history_with_bot_scope,
    read_forgotten_lines, read_tombstones, scrub_content_against_tombstones,
};
use crate::history::{
    AppendHistoryOptions, append_history_for_page, append_history_run, compute_unified_diff,
    find_revision_content, list_history_runs, mark_run_reverted, pin_history_revision,
    read_history_for_page, read_history_runs, three_way_reverse_merge,
    trim_all_history_with_global_cap,
};
use crate::index::{IndexDoc, MemoryIndex};
use crate::io::{
    atomic_remove, atomic_write, ensure_frontmatter_ulid, file_mtime_rfc3339, generate_ulid,
    has_git_dir, normalize_lf, now_ms, now_rfc3339, page_id_for_doc, parse_frontmatter,
    revision_for, safe_read_to_string, sha256_hex, today_utc_date,
};
use crate::lww::{LwwDecision, LwwRecord, resolve_lww};
use crate::paths::{
    FORGOTTEN_PATH, L1_FILES, MemoryPathInfo, check_path_collision, classify_path,
    episodic_date_from_path, is_shared_episodic_path, normalize_logical_path, path_to_slug,
    resolve_logical_path, resolve_no_symlinks, sanitize_slug,
};
use crate::search::{
    HybridSearchV2Request, HybridSearchV2Result, SearchableDoc, run_hybrid_search,
    run_hybrid_search_v2,
};
use crate::secrets::scan_for_secrets;
use crate::semantic::{Embedder, VectorIndex};
use crate::sync_db::{InboxInsertResult, SyncDb, SyncLimits};

pub use crate::sync_db::GcOutcome;

/// All errors returned by `goat2-memory`.
#[derive(Debug, Error)]
pub enum MemoryError {
    #[error("invalid memory path `{path}`: {reason}")]
    InvalidPath { path: String, reason: String },

    #[error("symlink refused at `{path}`")]
    SymlinkRefused { path: String },

    #[error("write refused: detected secret pattern(s): {rules:?}")]
    SecretRefused { rules: Vec<String> },

    #[error("optimistic concurrency conflict: current revision is {current_revision}")]
    Conflict {
        current_revision: String,
        current_content: String,
    },

    #[error(
        "shrink gate refused edit on `{path}`: {old_bytes} -> {new_bytes} bytes ({drop_percent}% drop; set allow_shrink=true to override)"
    )]
    ShrinkGateRefused {
        path: String,
        old_bytes: u64,
        new_bytes: u64,
        drop_percent: u64,
    },

    #[error(
        "file `{path}` exceeds size cap ({bytes} > {max_bytes} bytes); shorten content and retry"
    )]
    FileTooLarge {
        path: String,
        bytes: u64,
        max_bytes: u64,
    },

    #[error(
        "memory file budget exceeded ({projected_bytes} > {hard_bytes} bytes hard cap, current {current_bytes} bytes)"
    )]
    BudgetExceeded {
        current_bytes: u64,
        projected_bytes: u64,
        hard_bytes: u64,
    },

    #[error("content is forbidden by forget tombstone `{tombstone_id}`")]
    Forgotten { tombstone_id: String },

    #[error("memory file not found: `{path}`")]
    NotFound { path: String },

    #[error("memory path `{path}` is read-only and cannot be edited directly")]
    ReadOnlyPath { path: String },

    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("memory search index unavailable: {0}")]
    IndexUnavailable(String),

    #[error("snapshot exceeds maximum size ({bytes} > {max_bytes} bytes)")]
    SnapshotTooLarge { bytes: u64, max_bytes: u64 },

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Configuration for `MemoryStore` (defaults to `goat2_contracts::limits`).
#[derive(Debug, Clone)]
pub struct MemoryStoreConfig {
    pub l1_file_max_bytes: usize,
    pub page_max_bytes: usize,
    pub episodic_shard_max_bytes: usize,
    pub history_max_versions: usize,
    pub history_max_bytes_per_file: usize,
    pub history_global_max_bytes: u64,
    pub history_autosave_coalesce_secs: u64,
    pub files_target_bytes: u64,
    pub files_hard_bytes: u64,
    pub shrink_gate_min_bytes: usize,
    pub shrink_gate_max_drop_percent: usize,
    pub search_time_budget_ms: u64,
    pub search_byte_budget: u64,
    pub snapshot_max_bytes: u64,
    pub sync_limits: SyncLimits,
}

impl Default for MemoryStoreConfig {
    fn default() -> Self {
        Self {
            l1_file_max_bytes: MEMORY_L1_FILE_MAX_BYTES,
            page_max_bytes: MEMORY_PAGE_MAX_BYTES,
            episodic_shard_max_bytes: MEMORY_EPISODIC_SHARD_MAX_BYTES,
            history_max_versions: MEMORY_HISTORY_MAX_VERSIONS,
            history_max_bytes_per_file: MEMORY_HISTORY_MAX_BYTES_PER_FILE,
            history_global_max_bytes: MEMORY_HISTORY_GLOBAL_MAX_BYTES,
            history_autosave_coalesce_secs: MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS,
            files_target_bytes: MEMORY_FILES_TARGET_BYTES,
            files_hard_bytes: MEMORY_FILES_HARD_BYTES,
            shrink_gate_min_bytes: MEMORY_SHRINK_GATE_MIN_BYTES,
            shrink_gate_max_drop_percent: MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
            search_time_budget_ms: 2_000,
            search_byte_budget: 16 * 1024 * 1024,
            snapshot_max_bytes: MEMORY_SYNC_SNAPSHOT_MAX_BYTES,
            sync_limits: SyncLimits::default(),
        }
    }
}

/// Options for Memory v2 writes (`write_file_v2`).
#[derive(Debug, Clone)]
pub struct WriteV2Options {
    /// When `true`, ensures the written Markdown carries a frontmatter ULID `id`.
    pub ensure_ulid: bool,
    /// When `true`, coalesces consecutive external autosaves within 5 minutes in `.history/`.
    pub autosave: bool,
    /// When `true`, pins the previous revision as a dream/revert pre-image in `.history/`.
    pub pin_preimage: bool,
    /// Kind of run recorded in `.history/runs.jsonl`.
    pub run_kind: MemoryHistoryRunKind,
    /// Optional human-readable summary for `.history/runs.jsonl`.
    pub run_summary: Option<String>,
    /// Whether to append a run manifest to `.history/runs.jsonl` when content changes.
    pub record_run: bool,
}

impl Default for WriteV2Options {
    fn default() -> Self {
        Self {
            ensure_ulid: false,
            autosave: false,
            pin_preimage: false,
            run_kind: MemoryHistoryRunKind::Edit,
            run_summary: None,
            record_run: true,
        }
    }
}

/// Request to create or update a memory Markdown file.
#[derive(Debug, Clone)]
pub struct EditRequest {
    pub path: String,
    pub content: String,
    pub base_revision: Option<String>,
    pub require_base_if_exists: bool,
    pub allow_shrink: bool,
    pub actor: String,
    pub source: Option<String>,
}

/// Request to store or update a structured memory fact.
#[derive(Debug, Clone)]
pub struct RememberRequest {
    pub scope: MemoryScope,
    pub text: String,
    pub memory_id: Option<String>,
    pub project_key: Option<String>,
    pub thread_id: Option<String>,
    pub source_id: Option<String>,
    pub actor: String,
    pub provenance: Option<String>,
}

/// Request to forget and purge memory matching one or more selectors.
#[derive(Debug, Clone, Default)]
pub struct ForgetRequest {
    pub memory_id: Option<String>,
    pub sentence: Option<String>,
    pub source_id: Option<String>,
    pub path: Option<String>,
    pub actor: String,
    /// When set (MCP thread callers), private `threads/<other>.md` files and history belonging
    /// to other threads are strictly excluded from matching, purging, and reporting.
    pub caller_thread_id: Option<String>,
}

/// Request to execute hybrid memory search.
#[derive(Debug, Clone)]
pub struct SearchRequest {
    pub query: String,
    pub scope: Option<MemoryScope>,
    pub project_key: Option<String>,
    pub thread_id: Option<String>,
    pub limit: Option<usize>,
    pub time_budget_ms: Option<u64>,
    pub byte_budget: Option<u64>,
}

/// Outcome of applying a batch of remote sync operations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyBatchOutcome {
    pub applied_ops: u32,
    pub duplicate_ops: u32,
    pub buffered_ops: u32,
    pub dropped_ops: u32,
    pub conflicts_created: u32,
    pub snapshot_needed: bool,
    /// Sorted, deduplicated relative paths created or updated on disk by this batch.
    pub written_paths: Vec<String>,
    /// Sorted, deduplicated relative paths removed from disk by this batch.
    pub removed_paths: Vec<String>,
}

/// Outcome of applying one snapshot chunk (or complete snapshot).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplySnapshotOutcome {
    pub conflicts_created: u32,
    /// Sorted, deduplicated relative paths created or updated on disk by this chunk.
    pub written_paths: Vec<String>,
    /// Sorted, deduplicated relative paths removed from disk by this chunk.
    pub removed_paths: Vec<String>,
}

/// Outcome of pruning expired episodic shards under a retention policy (`30d` or `90d`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PruneExpiredEpisodicResult {
    /// Total number of expired shards overwritten with provenance stubs.
    pub pruned_shards: u32,
    /// Sorted relative paths of shards modified on disk (for watcher suppression).
    pub modified_paths: Vec<String>,
    /// Tombstone IDs recorded for the pruned shards (for per-device purge ACK tracking).
    pub tombstone_ids: Vec<String>,
}

/// One chunk of a full memory snapshot built for a lagging peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySnapshotChunkData {
    pub seq: u32,
    pub total_chunks: u32,
    pub files: Vec<MemorySnapshotFile>,
    pub forgotten_lines: Vec<String>,
    pub vector: MemoryVersionVector,
}

/// Hard upper bound on total conflict files a remote peer may materialize in `conflicts/`.
const MAX_REMOTE_CONFLICT_FILES: usize = 256;

/// Authoritative Markdown-first memory store and multi-device sync engine.
pub struct MemoryStore {
    root: PathBuf,
    device_id: String,
    config: MemoryStoreConfig,
    index: MemoryIndex,
    vector_index: VectorIndex,
    sync_db: SyncDb,
    mutation_epoch: u64,
}

impl MemoryStore {
    /// Opens (or initializes) a memory store at `root` for `device_id` using default production limits.
    pub fn open(root: impl AsRef<Path>, device_id: impl Into<String>) -> Result<Self, MemoryError> {
        Self::open_with_config(root, device_id, MemoryStoreConfig::default())
    }

    /// Opens (or initializes) a memory store with custom configuration.
    pub fn open_with_config(
        root: impl AsRef<Path>,
        device_id: impl Into<String>,
        config: MemoryStoreConfig,
    ) -> Result<Self, MemoryError> {
        let root = root.as_ref().to_path_buf();
        if let Ok(meta) = fs::symlink_metadata(&root)
            && meta.file_type().is_symlink()
        {
            return Err(MemoryError::SymlinkRefused {
                path: root.display().to_string(),
            });
        }
        fs::create_dir_all(&root)?;

        let device_id = sanitize_slug(&device_id.into());
        let _ = migrate_legacy_plaintext_tombstones(&root)?;
        let has_existing_files = has_any_memory_files(&root)?;
        let index = MemoryIndex::open(&root, has_existing_files)?;
        let vector_index = VectorIndex::open(&root);
        let sync_db = SyncDb::open(&root, &device_id, config.sync_limits)?;

        Ok(Self {
            root,
            device_id,
            config,
            index,
            vector_index,
            sync_db,
            mutation_epoch: 0,
        })
    }

    /// Monotonic counter bumped on every content/path/forget mutation so unlocked vector rebuilds
    /// cannot commit stale pre-forget/pre-edit snapshots.
    pub fn mutation_epoch(&self) -> u64 {
        self.mutation_epoch
    }

    fn bump_mutation_epoch(&mut self) {
        self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn config(&self) -> &MemoryStoreConfig {
        &self.config
    }

    pub fn vector_index(&self) -> &VectorIndex {
        &self.vector_index
    }

    /// Explicitly overrides index state (e.g., to mark `Building` during background rebuilds or tests).
    pub fn set_index_state(&mut self, state: MemoryIndexState, error: Option<String>) {
        self.index.set_state(state, error);
    }

    /// Lists memory files (including virtual merged `episodic/YYYY-MM-DD.md` views).
    pub fn list_files(
        &self,
        prefix: Option<&str>,
        include_conflicts: bool,
    ) -> Result<Vec<MemoryFileEntry>, MemoryError> {
        let conflicts_by_slug = self.collect_conflicts_by_slug()?;
        let mut entries = Vec::new();

        // 1. L1 files
        for &l1 in L1_FILES {
            if let Some(entry) = self.build_regular_entry(l1, &conflicts_by_slug)? {
                entries.push(entry);
            }
        }

        // 2. Scoped markdown directories (v1 + v2 machines/companies)
        for dir_name in [
            "projects",
            "machines",
            "companies",
            "concepts",
            "agent",
            "people",
            "sites",
            "threads",
        ] {
            let dir = resolve_no_symlinks(&self.root, Path::new(dir_name))?;
            if !dir.exists() {
                continue;
            }
            let mut names = Vec::new();
            for item in fs::read_dir(&dir)? {
                let item = item?;
                if let Some(name) = item.file_name().to_str()
                    && name.ends_with(".md")
                    && !name.starts_with('.')
                {
                    names.push(name.to_owned());
                }
            }
            names.sort();
            for name in names {
                let rel = format!("{dir_name}/{name}");
                if let Some(entry) = self.build_regular_entry(&rel, &conflicts_by_slug)? {
                    entries.push(entry);
                }
            }
            for rel in parts::list_member_pages(&self.root, dir_name)? {
                if let Some(entry) = self.build_regular_entry(&rel, &conflicts_by_slug)? {
                    entries.push(entry);
                }
            }
        }

        // 2b. Bot directories (`bots/<botId>/MEMORY.md` and `bots/<botId>/routines/<id>.md`)
        let bots_dir = resolve_no_symlinks(&self.root, Path::new("bots"))?;
        if bots_dir.exists() {
            let mut bot_ids = Vec::new();
            for item in fs::read_dir(&bots_dir)? {
                let item = item?;
                if item.file_type()?.is_dir()
                    && let Some(bot_id) = item.file_name().to_str()
                    && !bot_id.starts_with('.')
                {
                    bot_ids.push(bot_id.to_owned());
                }
            }
            bot_ids.sort();
            for bot_id in bot_ids {
                let mem_rel = format!("bots/{bot_id}/MEMORY.md");
                if let Some(entry) = self.build_regular_entry(&mem_rel, &conflicts_by_slug)? {
                    entries.push(entry);
                }
                let routines_rel = Path::new("bots").join(&bot_id).join("routines");
                let routines_dir = resolve_no_symlinks(&self.root, &routines_rel)?;
                if routines_dir.exists() {
                    let mut rnames = Vec::new();
                    for item in fs::read_dir(&routines_dir)? {
                        let item = item?;
                        if let Some(name) = item.file_name().to_str()
                            && name.ends_with(".md")
                            && !name.starts_with('.')
                        {
                            rnames.push(name.to_owned());
                        }
                    }
                    rnames.sort();
                    for name in rnames {
                        let rel = format!("bots/{bot_id}/routines/{name}");
                        if let Some(entry) = self.build_regular_entry(&rel, &conflicts_by_slug)? {
                            entries.push(entry);
                        }
                    }
                }
                let bot_ep_rel = Path::new("bots").join(&bot_id).join("episodic");
                let bot_ep_dir = resolve_no_symlinks(&self.root, &bot_ep_rel)?;
                if bot_ep_dir.exists() {
                    let mut dates = Vec::new();
                    for date_item in fs::read_dir(&bot_ep_dir)? {
                        let date_item = date_item?;
                        if date_item.file_type()?.is_dir()
                            && let Some(date) = date_item.file_name().to_str()
                            && !date.starts_with('.')
                        {
                            dates.push(date.to_owned());
                        }
                    }
                    dates.sort();
                    for date in dates {
                        let date_rel = bot_ep_rel.join(&date);
                        let date_dir = resolve_no_symlinks(&self.root, &date_rel)?;
                        let mut shards = Vec::new();
                        for shard_item in fs::read_dir(&date_dir)? {
                            let shard_item = shard_item?;
                            let ft = shard_item.file_type()?;
                            if ft.is_symlink() || !ft.is_file() {
                                continue;
                            }
                            if let Some(name) = shard_item.file_name().to_str()
                                && (name.ends_with(".md") || name.ends_with(".jsonl"))
                                && !name.starts_with('.')
                            {
                                shards.push(name.to_owned());
                            }
                        }
                        shards.sort();
                        for name in shards {
                            let rel = format!("bots/{bot_id}/episodic/{date}/{name}");
                            if let Some(entry) =
                                self.build_regular_entry(&rel, &conflicts_by_slug)?
                            {
                                entries.push(entry);
                            }
                        }
                    }
                }
            }
        }

        // 3. Episodic virtual merged views (`episodic/YYYY-MM-DD.md`)
        for date in list_dates(&self.root)? {
            if let Some(merged) = render_merged_date(&self.root, &date)? {
                let labels = labels::derive_file_labels(&merged.path, &merged.content);
                entries.push(MemoryFileEntry {
                    path: merged.path,
                    kind: MemoryFileKind::Episodic,
                    bytes: merged.bytes,
                    revision: merged.revision,
                    updated_at: merged.updated_at,
                    synced: true,
                    virtual_merged: true,
                    has_conflict: false,
                    provenance: None,
                    title: labels.title,
                    subtitle: labels.subtitle,
                    summary: labels.summary,
                });
            }
        }

        // 4. Optional conflict files
        if include_conflicts {
            for paths in conflicts_by_slug.values() {
                for cpath in paths {
                    if let Some(entry) = self.build_regular_entry(cpath, &conflicts_by_slug)? {
                        entries.push(entry);
                    }
                }
            }
        }

        // 5. Filter by optional prefix
        if let Some(pref) = prefix {
            let pref = pref.trim();
            if !pref.is_empty() {
                entries.retain(|e| e.path.starts_with(pref));
            }
        }

        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    /// Reads one memory file (or virtual merged `episodic/YYYY-MM-DD.md`) with optional history & conflict paths.
    pub fn read_file(
        &self,
        path: &str,
        include_history: bool,
    ) -> Result<MemoryFileDocument, MemoryError> {
        let info = classify_path(path)?;

        if info.virtual_merged {
            let date =
                episodic_date_from_path(&info.path).ok_or_else(|| MemoryError::InvalidPath {
                    path: info.path.clone(),
                    reason: "invalid episodic date".to_owned(),
                })?;
            let merged =
                render_merged_date(&self.root, date)?.ok_or_else(|| MemoryError::NotFound {
                    path: info.path.clone(),
                })?;
            return Ok(MemoryFileDocument {
                path: merged.path,
                kind: MemoryFileKind::Episodic,
                content: merged.content,
                revision: merged.revision,
                bytes: merged.bytes,
                updated_at: merged.updated_at,
                synced: true,
                virtual_merged: true,
                history: if include_history {
                    Some(Vec::new())
                } else {
                    None
                },
                conflicts: Vec::new(),
            });
        }

        let (_, abs) = resolve_logical_path(&self.root, &info.path)?;
        let content = safe_read_to_string(&self.root, Path::new(&info.path))?.ok_or_else(|| {
            MemoryError::NotFound {
                path: info.path.clone(),
            }
        })?;
        let bytes = content.len() as u64;
        let revision = revision_for(content.as_bytes());
        let updated_at = file_mtime_rfc3339(&abs);
        let page_id = page_id_for_doc(&info.path, &content);
        let history = if include_history {
            Some(read_history_for_page(&self.root, &page_id, &info.path)?)
        } else {
            None
        };
        let conflicts = self
            .collect_conflicts_by_slug()?
            .remove(&path_to_slug(&info.path))
            .unwrap_or_default();

        Ok(MemoryFileDocument {
            path: info.path,
            kind: info.kind,
            content,
            revision,
            bytes,
            updated_at,
            synced: info.synced,
            virtual_merged: false,
            history,
            conflicts,
        })
    }

    /// Creates or edits a memory Markdown file with secret/PII guard, size cap, shrink gate,
    /// hard file budget, optimistic concurrency, NFC/LF normalization, collision refusal,
    /// atomic write, page-ID history append, run ledger recording, FTS update, and sync op.
    pub fn write_file(&mut self, req: EditRequest) -> Result<MemoryEditResult, MemoryError> {
        let (res, _) = self.write_file_v2(req, WriteV2Options::default())?;
        Ok(res)
    }

    /// Memory v2 write supporting optional ULID injection, external autosave coalescing,
    /// pinned dream/revert pre-images, and typed `.history/runs.jsonl` recording.
    pub fn write_file_v2(
        &mut self,
        req: EditRequest,
        opts: WriteV2Options,
    ) -> Result<(MemoryEditResult, Option<MemoryHistoryRun>), MemoryError> {
        let info = classify_path(&req.path)?;
        if !info.writable_by_edit {
            return Err(MemoryError::ReadOnlyPath { path: info.path });
        }

        // 0. Refuse NFC-vs-NFD and case-insensitive sibling path collisions.
        check_path_collision(&self.root, &info.path)?;

        // Read existing content early so `ensure_ulid` preserves an existing page's ULID rather
        // than minting a new ID when an edit omits frontmatter.
        let existing = safe_read_to_string(&self.root, Path::new(&info.path))?;
        let created = existing.is_none();
        let old_bytes = existing.as_ref().map_or(0usize, String::len);
        let previous_revision = existing.as_ref().map(|c| revision_for(c.as_bytes()));

        // Normalize line endings to LF before scanning, hashing, and writing.
        let mut content = normalize_lf(&req.content);
        let now_str = now_rfc3339();
        if opts.ensure_ulid {
            if parse_frontmatter(&content).id().is_none()
                && let Some(existing_id) = existing
                    .as_deref()
                    .and_then(|prev| parse_frontmatter(prev).id().map(str::to_owned))
                    .filter(|id| crate::io::is_valid_ulid(id))
            {
                let fm = parse_frontmatter(&content);
                if fm.body_start_offset > 0 {
                    // Existing frontmatter block without `id:` -> insert preserved ULID.
                    let after_open = content.find('\n').map_or(0, |i| i + 1);
                    let mut rebuilt = String::with_capacity(content.len() + 40);
                    rebuilt.push_str(&content[..after_open]);
                    rebuilt.push_str(&format!("id: {existing_id}\n"));
                    rebuilt.push_str(&content[after_open..]);
                    content = rebuilt;
                } else {
                    content = format!(
                        "---\nid: {existing_id}\nkind: {}\nupdated: {now_str}\n---\n\n{content}",
                        kind_to_str(info.kind)
                    );
                }
            } else {
                let (with_ulid, _) = ensure_frontmatter_ulid(
                    &content,
                    Some(kind_to_str(info.kind)),
                    None,
                    Some(&now_str),
                );
                content = with_ulid;
            }
        }

        // 1. Secret & PII refusal guard (never echoes secrets/PII)
        if let Err(rules) = scan_for_secrets(&content) {
            return Err(MemoryError::SecretRefused { rules });
        }

        // 2. Per-file size cap (L1 / Bot MEMORY.md = 8 KiB, topic pages = 64 KiB)
        let cap = self.file_cap_for(&info);
        let new_bytes = content.len();
        if new_bytes > cap {
            return Err(MemoryError::FileTooLarge {
                path: info.path,
                bytes: new_bytes as u64,
                max_bytes: cap as u64,
            });
        }

        // 3. Anti-resurrection check against `forgotten.jsonl`
        let tombstones = read_tombstones(&self.root)?;
        if let Some(ts) = check_anti_resurrection(
            &tombstones,
            Some(&info.path),
            None,
            req.source.as_deref(),
            &content,
        ) {
            return Err(MemoryError::Forgotten {
                tombstone_id: ts.tombstone_id.clone(),
            });
        }

        // 5. Optimistic concurrency check
        if let Some(cur_content) = &existing {
            let cur_rev = previous_revision.as_ref().expect("existing has revision");
            match &req.base_revision {
                Some(base) if base != cur_rev => {
                    return Err(MemoryError::Conflict {
                        current_revision: cur_rev.clone(),
                        current_content: cur_content.clone(),
                    });
                }
                None if req.require_base_if_exists => {
                    return Err(MemoryError::Conflict {
                        current_revision: cur_rev.clone(),
                        current_content: cur_content.clone(),
                    });
                }
                _ => {}
            }
        } else if let Some(base) = &req.base_revision
            && !base.is_empty()
        {
            return Err(MemoryError::Conflict {
                current_revision: String::new(),
                current_content: String::new(),
            });
        }

        // 6. Shrink gate: refuse >50% drop on files > 4 KiB unless `allow_shrink` is true
        if !req.allow_shrink
            && old_bytes > self.config.shrink_gate_min_bytes
            && new_bytes < old_bytes
        {
            let dropped = old_bytes - new_bytes;
            let drop_percent = (dropped * 100) / old_bytes;
            if drop_percent > self.config.shrink_gate_max_drop_percent {
                return Err(MemoryError::ShrinkGateRefused {
                    path: info.path,
                    old_bytes: old_bytes as u64,
                    new_bytes: new_bytes as u64,
                    drop_percent: drop_percent as u64,
                });
            }
        }

        // 7. Hard file budget (64 MiB): shrinking writes (new_bytes <= old_bytes) ALWAYS allowed!
        check_file_write_budget(
            &self.root,
            old_bytes as u64,
            new_bytes as u64,
            self.config.files_hard_bytes,
        )?;

        // Determine stable page ID (prefer frontmatter ULID `id`, fall back to existing frontmatter
        // `id`, else deterministic NFC path slug).
        let page_id = crate::io::resolve_page_id(&info.path, &content, existing.as_deref());

        // Pin existing pre-image before writing if requested (e.g. Dreaming or Revert).
        if opts.pin_preimage
            && let (Some(prev_content), Some(prev_rev)) = (&existing, &previous_revision)
        {
            let pinned_existing = pin_history_revision(&self.root, &page_id, prev_rev)?;
            if !pinned_existing {
                append_history_for_page(
                    &self.root,
                    &page_id,
                    &info.path,
                    MemoryHistoryEntry {
                        revision: prev_rev.clone(),
                        previous_revision: None,
                        at: now_str.clone(),
                        actor: req.actor.clone(),
                        source: Some("preimage".to_owned()),
                        content: prev_content.clone(),
                    },
                    self.config.history_max_versions,
                    self.config.history_max_bytes_per_file,
                    AppendHistoryOptions {
                        pinned: true,
                        autosave: false,
                        coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                        global_max_bytes: self.config.history_global_max_bytes,
                    },
                )?;
            }
        }

        // 8. Atomic write
        if req.base_revision.as_deref() == Some("") {
            match crate::io::atomic_write_new(&self.root, Path::new(&info.path), content.as_bytes())
            {
                Err(MemoryError::Io(err)) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let current = safe_read_to_string(&self.root, Path::new(&info.path))?;
                    return Err(MemoryError::Conflict {
                        current_revision: current
                            .as_ref()
                            .map_or_else(String::new, |c| revision_for(c.as_bytes())),
                        current_content: current.unwrap_or_default(),
                    });
                }
                result => result?,
            }
        } else {
            atomic_write(&self.root, Path::new(&info.path), content.as_bytes())?;
        }
        let revision = revision_for(content.as_bytes());
        let sha = sha256_hex(content.as_bytes());
        let ts_ms = now_ms();

        // 9. Append local page-ID history (per-file + 16 MiB global cap + 5m autosave coalesce).
        // When `pin_preimage` is set (Dreaming/Revert), also pin the after-image so 3-way reverse
        // merge still has an exact base even after >20 later edits!
        append_history_for_page(
            &self.root,
            &page_id,
            &info.path,
            MemoryHistoryEntry {
                revision: revision.clone(),
                previous_revision: previous_revision.clone(),
                at: now_str.clone(),
                actor: req.actor.clone(),
                source: req.source.clone(),
                content: content.clone(),
            },
            self.config.history_max_versions,
            self.config.history_max_bytes_per_file,
            AppendHistoryOptions {
                pinned: opts.pin_preimage,
                autosave: opts.autosave,
                coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                global_max_bytes: self.config.history_global_max_bytes,
            },
        )?;

        // 9b. Append run manifest to `.history/runs.jsonl` when content changed.
        // Coalesced autosaves overwrite previous snapshots and are recorded as non-revertible.
        let recorded_run = if opts.record_run && existing.as_deref() != Some(content.as_str()) {
            let computed =
                compute_unified_diff(&info.path, existing.as_deref().unwrap_or(""), &content);
            let summary = opts.run_summary.unwrap_or_else(|| {
                if created {
                    format!("Created {} (+{} facts)", info.path, computed.facts_added)
                } else {
                    format!(
                        "Updated {} (+{} added, {} moved to History, {} removed)",
                        info.path,
                        computed.facts_added,
                        computed.facts_moved_to_history,
                        computed.facts_removed
                    )
                }
            });
            let run = MemoryHistoryRun {
                run_id: format!("run-{}", generate_ulid()),
                kind: opts.run_kind,
                at: now_str.clone(),
                actor: req.actor,
                device_id: self.device_id.clone(),
                summary,
                revertible: !opts.autosave,
                reverted_by: None,
                files: vec![MemoryHistoryRunFileDiff {
                    page_id,
                    path: info.path.clone(),
                    before_revision: previous_revision.clone(),
                    after_revision: Some(revision.clone()),
                    unified_diff: computed.unified_diff,
                    facts_added: computed.facts_added,
                    facts_moved_to_history: computed.facts_moved_to_history,
                    facts_removed: computed.facts_removed,
                }],
            };
            Some(append_history_run(
                &self.root,
                run,
                self.config.history_global_max_bytes,
            )?)
        } else {
            None
        };

        // 10. Update derived FTS index and invalidate stale vector entries for this path
        self.index.upsert_doc(&IndexDoc {
            path: info.path.clone(),
            kind: kind_to_str(info.kind).to_owned(),
            revision: revision.clone(),
            updated_at: now_str,
            bytes: new_bytes as u64,
            content: content.clone(),
        })?;
        self.bump_mutation_epoch();
        if self.vector_index.is_available() {
            let _ = self.vector_index.remove_path(&info.path);
        }

        // 11. Emit sync op (only for synced paths!) and update LWW record
        if info.synced {
            let kind = if info.kind == MemoryFileKind::Conflict {
                MemoryOpKind::Conflict
            } else {
                MemoryOpKind::Put
            };
            let prior_base = self.sync_db.get_lww(&info.path)?.map(|r| (r.hlc, r.origin));
            let op = self.sync_db.append_local_op(
                &info.path,
                kind,
                Some(sha.clone()),
                Some(content),
                None,
                prior_base,
                ts_ms,
            )?;
            self.sync_db.set_lww(&LwwRecord {
                path: info.path.clone(),
                hlc: op.hlc,
                origin: self.device_id.clone(),
                content_sha256: sha,
                deleted: false,
            })?;
        }

        Ok((
            MemoryEditResult {
                path: info.path,
                revision,
                previous_revision,
                bytes: new_bytes as u64,
                created,
            },
            recorded_run,
        ))
    }

    /// Normal revertible file removal (distinct from Permanent Forget: pins pre-image in
    /// `.history/<pageId>.jsonl`, records a revertible `Remove` run in `.history/runs.jsonl`,
    /// and does NOT write a tombstone to `forgotten.jsonl`).
    pub fn remove_file(
        &mut self,
        path: &str,
        actor: &str,
    ) -> Result<MemoryHistoryRun, MemoryError> {
        let info = classify_path(path)?;
        if !info.writable_by_edit {
            return Err(MemoryError::ReadOnlyPath { path: info.path });
        }
        let existing =
            safe_read_to_string(&self.root, Path::new(&info.path))?.ok_or_else(|| {
                MemoryError::NotFound {
                    path: info.path.clone(),
                }
            })?;
        let page_id = page_id_for_doc(&info.path, &existing);
        let prev_rev = revision_for(existing.as_bytes());
        let now_str = now_rfc3339();
        let ts_ms = now_ms();

        // Ensure pre-image exists and is pinned in `.history/<pageId>.jsonl`.
        let pinned_existing = pin_history_revision(&self.root, &page_id, &prev_rev)?;
        if !pinned_existing {
            append_history_for_page(
                &self.root,
                &page_id,
                &info.path,
                MemoryHistoryEntry {
                    revision: prev_rev.clone(),
                    previous_revision: None,
                    at: now_str.clone(),
                    actor: actor.to_owned(),
                    source: Some("remove_preimage".to_owned()),
                    content: existing.clone(),
                },
                self.config.history_max_versions,
                self.config.history_max_bytes_per_file,
                AppendHistoryOptions {
                    pinned: true,
                    autosave: false,
                    coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                    global_max_bytes: self.config.history_global_max_bytes,
                },
            )?;
        }

        let _ = atomic_remove(&self.root, Path::new(&info.path))?;
        self.index.remove_doc(&info.path)?;
        self.bump_mutation_epoch();
        if self.vector_index.is_available() {
            let _ = self.vector_index.remove_path(&info.path);
        }

        if info.synced {
            let prior_base = self.sync_db.get_lww(&info.path)?.map(|r| (r.hlc, r.origin));
            let op = self.sync_db.append_local_op(
                &info.path,
                MemoryOpKind::Delete,
                None,
                None,
                None,
                prior_base,
                ts_ms,
            )?;
            self.sync_db.set_lww(&LwwRecord {
                path: info.path.clone(),
                hlc: op.hlc,
                origin: self.device_id.clone(),
                content_sha256: String::new(),
                deleted: true,
            })?;
        }

        let computed = compute_unified_diff(&info.path, &existing, "");
        let run = MemoryHistoryRun {
            run_id: format!("run-{}", generate_ulid()),
            kind: MemoryHistoryRunKind::Remove,
            at: now_str,
            actor: actor.to_owned(),
            device_id: self.device_id.clone(),
            summary: format!("Removed {}", info.path),
            revertible: true,
            reverted_by: None,
            files: vec![MemoryHistoryRunFileDiff {
                page_id,
                path: info.path,
                before_revision: Some(prev_rev),
                after_revision: None,
                unified_diff: computed.unified_diff,
                facts_added: computed.facts_added,
                facts_moved_to_history: computed.facts_moved_to_history,
                facts_removed: computed.facts_removed,
            }],
        };
        append_history_run(&self.root, run, self.config.history_global_max_bytes)
    }

    /// Appends one run manifest to `.history/runs.jsonl` under the configured 16 MiB global
    /// `.history/` cap (day-grouping `Extraction` runs per device).
    pub fn append_history_run(
        &self,
        run: MemoryHistoryRun,
    ) -> Result<MemoryHistoryRun, MemoryError> {
        append_history_run(&self.root, run, self.config.history_global_max_bytes)
    }

    /// Records a change an external editor (Obsidian, VS Code, Finder) already made on disk.
    ///
    /// `content: Some(..)` is a save: the new content is indexed in `.index/fts.sqlite`, synced
    /// via a Pen 2 `Put`/`Conflict` op (when `info.synced` and secret/tombstone/cap guards pass),
    /// appended to `.history/<pageId>.jsonl` as a coalesced autosave snapshot (at most one per
    /// 5-minute window per page), and recorded as a non-revertible `Edit` run in
    /// `.history/runs.jsonl`. `content: None` is a deletion: removes the path from FTS/vector
    /// indexes, appends a Pen 2 `Delete` op (when `info.synced`), and records a non-revertible
    /// `Remove` run against the latest recorded revision. Returns `None` when the path is not a
    /// writable memory page, is blocked by secret/tombstone/size guards, or no history run was
    /// emitted.
    pub fn record_external_change(
        &mut self,
        path: &str,
        content: Option<&str>,
        actor: &str,
    ) -> Result<Option<MemoryHistoryRun>, MemoryError> {
        self.record_external_change_with_history(path, content, actor, true)
    }

    /// Variant of [`Self::record_external_change`] allowing the caller (e.g. `MemoryService`
    /// watcher callback) to control whether `.history/` snapshots & run records are written while
    /// ALWAYS updating `.index/fts.sqlite`, invalidating stale vectors, and appending Pen 2
    /// `sync_db` `Put`/`Delete` ops for synced paths.
    pub fn record_external_change_with_history(
        &mut self,
        path: &str,
        content: Option<&str>,
        actor: &str,
        record_history: bool,
    ) -> Result<Option<MemoryHistoryRun>, MemoryError> {
        let info = classify_path(path)?;
        if !info.writable_by_edit {
            return Ok(None);
        }
        self.bump_mutation_epoch();
        let now_str = now_rfc3339();
        let ts_ms = now_ms();

        match content {
            Some(raw_c) => {
                let normalized = normalize_lf(raw_c);
                // Guard: never sync, index, or archive externally-written secrets, tombstoned
                // text, or files exceeding per-file caps.
                if scan_for_secrets(&normalized).is_err() {
                    return Ok(None);
                }
                if normalized.len() > self.file_cap_for(&info) {
                    return Ok(None);
                }
                let tombstones = read_tombstones(&self.root)?;
                if check_anti_resurrection(&tombstones, Some(&info.path), None, None, &normalized)
                    .is_some()
                {
                    return Ok(None);
                }

                let revision = revision_for(normalized.as_bytes());
                let sha = sha256_hex(normalized.as_bytes());

                // 1. Keep derived FTS5 index fresh and invalidate stale semantic vectors.
                self.index.upsert_doc(&IndexDoc {
                    path: info.path.clone(),
                    kind: kind_to_str(info.kind).to_owned(),
                    revision: revision.clone(),
                    updated_at: now_str.clone(),
                    bytes: normalized.len() as u64,
                    content: normalized.clone(),
                })?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }

                // 2. Append Pen 2 sync op + update LWW state when synced and content changed.
                if info.synced {
                    let existing_lww = self.sync_db.get_lww(&info.path)?;
                    let lww_unchanged = existing_lww
                        .as_ref()
                        .is_some_and(|r| !r.deleted && r.content_sha256 == sha);
                    if !lww_unchanged {
                        let op_kind = if info.kind == MemoryFileKind::Conflict {
                            MemoryOpKind::Conflict
                        } else {
                            MemoryOpKind::Put
                        };
                        let prior_base = existing_lww.map(|r| (r.hlc, r.origin));
                        let op = self.sync_db.append_local_op(
                            &info.path,
                            op_kind,
                            Some(sha.clone()),
                            Some(normalized.clone()),
                            None,
                            prior_base,
                            ts_ms,
                        )?;
                        self.sync_db.set_lww(&LwwRecord {
                            path: info.path.clone(),
                            hlc: op.hlc,
                            origin: self.device_id.clone(),
                            content_sha256: sha,
                            deleted: false,
                        })?;
                    }
                }

                if !record_history {
                    return Ok(None);
                }

                let slug_page_id = path_to_slug(&info.path);
                let page_id = page_id_for_doc(&info.path, &normalized);
                let previous =
                    crate::history::read_history_for_page(&self.root, &page_id, &info.path)?
                        .pop()
                        .or(if page_id == slug_page_id {
                            None
                        } else {
                            crate::history::read_history_for_page(
                                &self.root,
                                &slug_page_id,
                                &info.path,
                            )?
                            .pop()
                        });
                let previous_revision = previous.as_ref().map(|e| e.revision.clone());
                let previous_content = previous.as_ref().map_or("", |e| e.content.as_str());
                if previous_revision.as_deref() == Some(revision.as_str()) {
                    return Ok(None);
                }

                append_history_for_page(
                    &self.root,
                    &page_id,
                    &info.path,
                    MemoryHistoryEntry {
                        revision: revision.clone(),
                        previous_revision: previous_revision.clone(),
                        at: now_str.clone(),
                        actor: actor.to_owned(),
                        source: Some("external_edit".to_owned()),
                        content: normalized.clone(),
                    },
                    self.config.history_max_versions,
                    self.config.history_max_bytes_per_file,
                    AppendHistoryOptions {
                        pinned: false,
                        autosave: true,
                        coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                        global_max_bytes: self.config.history_global_max_bytes,
                    },
                )?;

                let computed = compute_unified_diff(&info.path, previous_content, &normalized);
                let run = MemoryHistoryRun {
                    run_id: format!("run-{}", generate_ulid()),
                    kind: MemoryHistoryRunKind::Edit,
                    at: now_str,
                    actor: actor.to_owned(),
                    device_id: self.device_id.clone(),
                    summary: format!("Edited {} outside GOAT", info.path),
                    revertible: false,
                    reverted_by: None,
                    files: vec![MemoryHistoryRunFileDiff {
                        page_id,
                        path: info.path,
                        before_revision: previous_revision,
                        after_revision: Some(revision),
                        unified_diff: computed.unified_diff,
                        facts_added: computed.facts_added,
                        facts_moved_to_history: computed.facts_moved_to_history,
                        facts_removed: computed.facts_removed,
                    }],
                };
                append_history_run(&self.root, run, self.config.history_global_max_bytes).map(Some)
            }
            None => {
                // 1. Remove from FTS5 & semantic vector index.
                self.index.remove_doc(&info.path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }

                // 2. Append Pen 2 Delete op + update LWW tombstone state when synced.
                if info.synced {
                    let existing_lww = self.sync_db.get_lww(&info.path)?;
                    let already_deleted = existing_lww.as_ref().is_some_and(|r| r.deleted);
                    if !already_deleted {
                        let prior_base = existing_lww.map(|r| (r.hlc, r.origin));
                        let op = self.sync_db.append_local_op(
                            &info.path,
                            MemoryOpKind::Delete,
                            None,
                            None,
                            None,
                            prior_base,
                            ts_ms,
                        )?;
                        self.sync_db.set_lww(&LwwRecord {
                            path: info.path.clone(),
                            hlc: op.hlc,
                            origin: self.device_id.clone(),
                            content_sha256: String::new(),
                            deleted: true,
                        })?;
                    }
                }

                if !record_history {
                    return Ok(None);
                }

                let page_id = path_to_slug(&info.path);
                let previous =
                    crate::history::read_history_for_page(&self.root, &page_id, &info.path)?.pop();
                let previous_revision = previous.as_ref().map(|e| e.revision.clone());
                let previous_content = previous.as_ref().map_or("", |e| e.content.as_str());
                let computed = compute_unified_diff(&info.path, previous_content, "");
                let run = MemoryHistoryRun {
                    run_id: format!("run-{}", generate_ulid()),
                    kind: MemoryHistoryRunKind::Remove,
                    at: now_str,
                    actor: actor.to_owned(),
                    device_id: self.device_id.clone(),
                    summary: format!("Removed {} outside GOAT", info.path),
                    revertible: false,
                    reverted_by: None,
                    files: vec![MemoryHistoryRunFileDiff {
                        page_id,
                        path: info.path,
                        before_revision: previous_revision,
                        after_revision: None,
                        unified_diff: computed.unified_diff,
                        facts_added: computed.facts_added,
                        facts_moved_to_history: computed.facts_moved_to_history,
                        facts_removed: computed.facts_removed,
                    }],
                };
                append_history_run(&self.root, run, self.config.history_global_max_bytes).map(Some)
            }
        }
    }

    /// Lists recorded history runs from `.history/runs.jsonl` (newest first).
    pub fn list_history_runs(
        &self,
        limit: Option<usize>,
        kind: Option<MemoryHistoryRunKind>,
    ) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
        list_history_runs(&self.root, limit, kind)
    }

    /// Reverts a recorded history run non-destructively via 3-way reverse merge (preserving later
    /// manual edits) with anti-resurrection tombstone re-checking, recording a revertible
    /// `Revert` run in `.history/runs.jsonl`.
    pub fn revert_run(
        &mut self,
        run_id: &str,
        path_filter: Option<&str>,
        actor: &str,
    ) -> Result<MemoryRevertResult, MemoryError> {
        let runs = read_history_runs(&self.root)?;
        let target_run = runs
            .into_iter()
            .find(|r| r.run_id == run_id)
            .ok_or_else(|| MemoryError::NotFound {
                path: format!(".history/runs.jsonl#{run_id}"),
            })?;

        if !target_run.revertible {
            return Err(MemoryError::InvalidRequest(format!(
                "history run `{run_id}` is not revertible"
            )));
        }

        let normalized_filter = path_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_logical_path);

        let tombstones = read_tombstones(&self.root)?;
        let now_str = now_rfc3339();
        let ts_ms = now_ms();

        // Phase 1: Pre-validate every file's revisions, reverse-merge, tombstones, secrets, size
        // caps, collisions, and hard budget BEFORE mutating any file on disk (atomic failure!).
        struct PlannedRevertFile {
            info: MemoryPathInfo,
            page_id: String,
            current: Option<String>,
            final_content: Option<String>,
            conflict_preimage: Option<String>,
            had_later_edits: bool,
            skip_all_tombstoned: bool,
        }

        let mut planned: Vec<PlannedRevertFile> = Vec::new();
        let mut skipped_tombstoned: u32 = 0;

        for file_diff in &target_run.files {
            // A split moves claims between a page and its part/history pages in one run, so a
            // filter on any member reverts the whole family together (never half of a move).
            if let Some(ref filter) = normalized_filter
                && !parts::same_page_family(&file_diff.path, filter)
            {
                continue;
            }
            let info = classify_path(&file_diff.path)?;
            if !info.writable_by_edit {
                continue;
            }

            let current = safe_read_to_string(&self.root, Path::new(&info.path))?;
            let before_content = match &file_diff.before_revision {
                Some(rev) => Some(
                    find_revision_content(&self.root, &file_diff.page_id, &info.path, rev)?
                        .ok_or_else(|| {
                            MemoryError::InvalidRequest(format!(
                                "pre-image revision `{rev}` for `{}` is no longer in history",
                                info.path
                            ))
                        })?,
                ),
                None => None,
            };
            // Distinguish `after_revision == None` (true Remove run) from an evicted after-image!
            // If `after_revision` was recorded but its content is no longer in history, refuse
            // rather than silently merging against an empty base.
            let after_content = match &file_diff.after_revision {
                Some(rev) => Some(
                    find_revision_content(&self.root, &file_diff.page_id, &info.path, rev)?
                        .ok_or_else(|| {
                            MemoryError::InvalidRequest(format!(
                                "after-image revision `{rev}` for `{}` is no longer in history",
                                info.path
                            ))
                        })?,
                ),
                None => None,
            };

            let (desired_content, had_later_edits, had_conflicts) =
                match (&before_content, &after_content, &current) {
                    (Some(before), Some(after), Some(cur)) => {
                        let merge = three_way_reverse_merge(before, after, cur);
                        (
                            Some(merge.merged),
                            merge.had_later_edits,
                            merge.had_conflicts,
                        )
                    }
                    (Some(before), None, Some(cur)) => {
                        // Target run was a `Remove`; user later recreated it.
                        let merge = three_way_reverse_merge(before, "", cur);
                        (
                            Some(merge.merged),
                            merge.had_later_edits,
                            merge.had_conflicts,
                        )
                    }
                    (Some(before), _, None) => (Some(before.clone()), false, false),
                    (None, Some(after), Some(cur)) => {
                        if cur == after {
                            (None, false, false)
                        } else {
                            let merge = three_way_reverse_merge("", after, cur);
                            if merge.merged.trim().is_empty() {
                                (None, merge.had_later_edits, merge.had_conflicts)
                            } else {
                                (
                                    Some(merge.merged),
                                    merge.had_later_edits,
                                    merge.had_conflicts,
                                )
                            }
                        }
                    }
                    (None, None, _) | (None, _, None) => (None, false, false),
                };

            // Enforce tombstone anti-resurrection check before accepting candidate content.
            let mut skip_all_tombstoned = false;
            let final_content: Option<String> = match desired_content {
                Some(candidate) => {
                    if check_anti_resurrection(
                        &tombstones,
                        Some(&info.path),
                        None,
                        None,
                        &candidate,
                    )
                    .is_some()
                    {
                        skipped_tombstoned = skipped_tombstoned.saturating_add(1);
                        match scrub_content_against_tombstones(&tombstones, &info.path, &candidate)
                        {
                            Some(clean)
                                if check_anti_resurrection(
                                    &tombstones,
                                    Some(&info.path),
                                    None,
                                    None,
                                    &clean,
                                )
                                .is_none() =>
                            {
                                Some(normalize_lf(&clean))
                            }
                            _ => {
                                skip_all_tombstoned = true;
                                None
                            }
                        }
                    } else {
                        Some(normalize_lf(&candidate))
                    }
                }
                None => None,
            };

            // Validate write guards (collision, secrets/PII, per-file cap, hard budget) upfront!
            if let Some(ref normalized) = final_content {
                check_path_collision(&self.root, &info.path)?;
                if let Err(rules) = scan_for_secrets(normalized) {
                    return Err(MemoryError::SecretRefused { rules });
                }
                let cap = self.file_cap_for(&info);
                if normalized.len() > cap {
                    return Err(MemoryError::FileTooLarge {
                        path: info.path.clone(),
                        bytes: normalized.len() as u64,
                        max_bytes: cap as u64,
                    });
                }
                let old_bytes = current.as_ref().map_or(0u64, |c| c.len() as u64);
                check_file_write_budget(
                    &self.root,
                    old_bytes,
                    normalized.len() as u64,
                    self.config.files_hard_bytes,
                )?;
            }

            // If a true line-level conflict occurred, prepare the displaced pre-run content for
            // `conflicts/<slug>/...` (scrubbed against tombstones & secrets so nothing leaks).
            let conflict_preimage = if had_conflicts
                && let Some(ref pre) = before_content
                && let Some(clean_pre) =
                    scrub_content_against_tombstones(&tombstones, &info.path, pre)
                && scan_for_secrets(&clean_pre).is_ok()
            {
                Some(normalize_lf(&clean_pre))
            } else {
                None
            };

            planned.push(PlannedRevertFile {
                info,
                page_id: file_diff.page_id.clone(),
                current,
                final_content,
                conflict_preimage,
                had_later_edits,
                skip_all_tombstoned,
            });
        }

        // Phase 2: Apply all pre-validated file operations cleanly.
        let mut restored_files: Vec<String> = Vec::new();
        let mut merged_with_later_edits: Vec<String> = Vec::new();
        let mut revert_diffs: Vec<MemoryHistoryRunFileDiff> = Vec::new();

        for plan in planned {
            if plan.skip_all_tombstoned {
                continue;
            }
            let info = plan.info;
            let current = plan.current;
            let current_rev = current.as_ref().map(|c| revision_for(c.as_bytes()));

            // Pin current pre-image before mutating so this revert itself is revertible!
            if let (Some(cur_str), Some(cur_rev)) = (&current, &current_rev) {
                let pinned = pin_history_revision(&self.root, &plan.page_id, cur_rev)?;
                if !pinned {
                    append_history_for_page(
                        &self.root,
                        &plan.page_id,
                        &info.path,
                        MemoryHistoryEntry {
                            revision: cur_rev.clone(),
                            previous_revision: None,
                            at: now_str.clone(),
                            actor: actor.to_owned(),
                            source: Some(format!("revert_preimage:{run_id}")),
                            content: cur_str.clone(),
                        },
                        self.config.history_max_versions,
                        self.config.history_max_bytes_per_file,
                        AppendHistoryOptions {
                            pinned: true,
                            autosave: false,
                            coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                            global_max_bytes: self.config.history_global_max_bytes,
                        },
                    )?;
                }
            }

            // Surface any overlapping 3-way merge conflict as a non-destructive conflict file.
            if let Some(conflict_body) = plan.conflict_preimage {
                let conflict_path = format!(
                    "conflicts/{}/{}-0-revert-{}.md",
                    path_to_slug(&info.path),
                    ts_ms,
                    sanitize_slug(run_id)
                );
                if classify_path(&conflict_path).is_ok() {
                    atomic_write(
                        &self.root,
                        Path::new(&conflict_path),
                        conflict_body.as_bytes(),
                    )?;
                    self.reindex_regular_file(&conflict_path)?;
                }
            }

            if let Some(normalized) = plan.final_content {
                atomic_write(&self.root, Path::new(&info.path), normalized.as_bytes())?;
                let new_rev = revision_for(normalized.as_bytes());
                let new_sha = sha256_hex(normalized.as_bytes());
                let page_id = page_id_for_doc(&info.path, &normalized);

                append_history_for_page(
                    &self.root,
                    &page_id,
                    &info.path,
                    MemoryHistoryEntry {
                        revision: new_rev.clone(),
                        previous_revision: current_rev.clone(),
                        at: now_str.clone(),
                        actor: actor.to_owned(),
                        source: Some(format!("revert:{run_id}")),
                        content: normalized.clone(),
                    },
                    self.config.history_max_versions,
                    self.config.history_max_bytes_per_file,
                    AppendHistoryOptions {
                        pinned: true,
                        autosave: false,
                        coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                        global_max_bytes: self.config.history_global_max_bytes,
                    },
                )?;

                self.index.upsert_doc(&IndexDoc {
                    path: info.path.clone(),
                    kind: kind_to_str(info.kind).to_owned(),
                    revision: new_rev.clone(),
                    updated_at: now_str.clone(),
                    bytes: normalized.len() as u64,
                    content: normalized.clone(),
                })?;
                self.bump_mutation_epoch();
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
                if info.synced {
                    let prior_base = self.sync_db.get_lww(&info.path)?.map(|r| (r.hlc, r.origin));
                    let op = self.sync_db.append_local_op(
                        &info.path,
                        MemoryOpKind::Put,
                        Some(new_sha.clone()),
                        Some(normalized.clone()),
                        None,
                        prior_base,
                        ts_ms,
                    )?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: op.hlc,
                        origin: self.device_id.clone(),
                        content_sha256: new_sha,
                        deleted: false,
                    })?;
                }

                let computed =
                    compute_unified_diff(&info.path, current.as_deref().unwrap_or(""), &normalized);
                revert_diffs.push(MemoryHistoryRunFileDiff {
                    page_id,
                    path: info.path.clone(),
                    before_revision: current_rev,
                    after_revision: Some(new_rev),
                    unified_diff: computed.unified_diff,
                    facts_added: computed.facts_added,
                    facts_moved_to_history: computed.facts_moved_to_history,
                    facts_removed: computed.facts_removed,
                });
            } else {
                let _ = atomic_remove(&self.root, Path::new(&info.path))?;
                self.index.remove_doc(&info.path)?;
                self.bump_mutation_epoch();
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
                if info.synced {
                    let prior_base = self.sync_db.get_lww(&info.path)?.map(|r| (r.hlc, r.origin));
                    let op = self.sync_db.append_local_op(
                        &info.path,
                        MemoryOpKind::Delete,
                        None,
                        None,
                        None,
                        prior_base,
                        ts_ms,
                    )?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: op.hlc,
                        origin: self.device_id.clone(),
                        content_sha256: String::new(),
                        deleted: true,
                    })?;
                }
                let computed =
                    compute_unified_diff(&info.path, current.as_deref().unwrap_or(""), "");
                revert_diffs.push(MemoryHistoryRunFileDiff {
                    page_id: plan.page_id,
                    path: info.path.clone(),
                    before_revision: current_rev,
                    after_revision: None,
                    unified_diff: computed.unified_diff,
                    facts_added: computed.facts_added,
                    facts_moved_to_history: computed.facts_moved_to_history,
                    facts_removed: computed.facts_removed,
                });
            }

            if plan.had_later_edits {
                merged_with_later_edits.push(info.path.clone());
            }
            restored_files.push(info.path);
        }

        let revert_run_id = format!("run-{}", generate_ulid());
        let revert_run = MemoryHistoryRun {
            run_id: revert_run_id.clone(),
            kind: MemoryHistoryRunKind::Revert,
            at: now_str,
            actor: actor.to_owned(),
            device_id: self.device_id.clone(),
            summary: format!(
                "Reverted {} ({} file(s) restored, {} merged, {} skipped tombstoned)",
                run_id,
                restored_files.len(),
                merged_with_later_edits.len(),
                skipped_tombstoned
            ),
            revertible: true,
            reverted_by: None,
            files: revert_diffs,
        };
        let _ = append_history_run(&self.root, revert_run, self.config.history_global_max_bytes)?;
        let _ = mark_run_reverted(&self.root, run_id, &revert_run_id)?;

        Ok(MemoryRevertResult {
            revert_run_id,
            target_run_id: run_id.to_owned(),
            restored_files,
            skipped_tombstoned,
            merged_with_later_edits,
        })
    }

    /// Remembers a structured fact into the scoped target file (and today's episodic shard for User scope).
    pub fn remember(&mut self, req: RememberRequest) -> Result<MemoryRememberResult, MemoryError> {
        let text = req.text.trim().to_owned();
        if text.is_empty() {
            return Err(MemoryError::InvalidRequest(
                "remember text cannot be empty".to_owned(),
            ));
        }

        if let Err(rules) = scan_for_secrets(&text) {
            return Err(MemoryError::SecretRefused { rules });
        }

        let target_path = match req.scope {
            MemoryScope::User => "MEMORY.md".to_owned(),
            MemoryScope::Project => {
                let pk = req
                    .project_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        MemoryError::InvalidRequest(
                            "project_key is required for project-scoped remember".to_owned(),
                        )
                    })?;
                format!("projects/{}.md", sanitize_slug(pk))
            }
            MemoryScope::Thread => {
                let tid = req
                    .thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        MemoryError::InvalidRequest(
                            "thread_id is required for thread-scoped remember".to_owned(),
                        )
                    })?;
                format!("threads/{}.md", sanitize_slug(tid))
            }
        };

        let memory_id = req
            .memory_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_slug)
            .unwrap_or_else(|| format!("m-{}", Uuid::new_v4().simple()));

        // Anti-resurrection check against `forgotten.jsonl`
        let tombstones = read_tombstones(&self.root)?;
        if let Some(ts) = check_anti_resurrection(
            &tombstones,
            Some(&target_path),
            Some(&memory_id),
            req.source_id.as_deref(),
            &text,
        ) {
            return Err(MemoryError::Forgotten {
                tombstone_id: ts.tombstone_id.clone(),
            });
        }

        let mut meta = format!("<!-- mem:{memory_id}");
        if let Some(src) = req
            .source_id
            .as_deref()
            .map(sanitize_comment_token)
            .filter(|s| !s.is_empty())
        {
            meta.push_str(&format!(" src:{src}"));
        }
        if let Some(prov) = req
            .provenance
            .as_deref()
            .map(sanitize_comment_token)
            .filter(|s| !s.is_empty())
        {
            meta.push_str(&format!(" provenance:{prov}"));
        }
        meta.push_str(" -->");
        let block = format!("{meta}\n- {text}");

        let existing =
            safe_read_to_string(&self.root, Path::new(&target_path))?.unwrap_or_default();
        let (new_content, replaced) = upsert_memory_block(&existing, &memory_id, &block);

        let edit_res = self.write_file(EditRequest {
            path: target_path.clone(),
            content: new_content,
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: req.actor.clone(),
            source: req.source_id.clone(),
        })?;

        // Append to today's per-device synced episodic shard ONLY when the target path itself is
        // synced (never leak `threads/*` or `projects/local-*` into synced episodic shards).
        let target_is_synced = classify_path(&target_path).is_ok_and(|info| info.synced);
        if target_is_synced {
            let date = today_utc_date();
            let rec = EpisodicRecord {
                id: memory_id.clone(),
                at: now_rfc3339(),
                device_id: self.device_id.clone(),
                actor: req.actor,
                scope: scope_to_str(req.scope).to_owned(),
                path: Some(target_path.clone()),
                source_id: req.source_id,
                text,
            };
            let _ = self.append_episodic_internal(&date, &rec);
        }

        Ok(MemoryRememberResult {
            memory_id,
            path: edit_res.path,
            revision: edit_res.revision,
            scope: req.scope,
            replaced,
        })
    }

    /// Appends one record directly to today's (or `date`'s) per-device episodic shard
    /// `episodic/YYYY-MM-DD/<deviceId>.jsonl`, enforcing shard cap (256 KiB) and file budget.
    pub fn append_episodic_record(
        &mut self,
        date: &str,
        record: EpisodicRecord,
    ) -> Result<String, MemoryError> {
        if let Err(rules) = scan_for_secrets(&record.text) {
            return Err(MemoryError::SecretRefused { rules });
        }
        let tombstones = read_tombstones(&self.root)?;
        if let Some(ts) = check_anti_resurrection(
            &tombstones,
            record.path.as_deref(),
            Some(&record.id),
            record.source_id.as_deref(),
            &record.text,
        ) {
            return Err(MemoryError::Forgotten {
                tombstone_id: ts.tombstone_id.clone(),
            });
        }
        self.append_episodic_internal(date, &record)
    }

    fn append_episodic_internal(
        &mut self,
        date: &str,
        record: &EpisodicRecord,
    ) -> Result<String, MemoryError> {
        let shard_path = episodic::shard_logical_path(date, &self.device_id)?;
        let old_bytes = safe_read_to_string(&self.root, Path::new(&shard_path))?
            .map_or(0u64, |s| s.len() as u64);
        let line_len = serde_json::to_string(record)?.len() as u64 + 1;
        check_file_write_budget(
            &self.root,
            old_bytes,
            old_bytes.saturating_add(line_len),
            self.config.files_hard_bytes,
        )?;

        let (rel_path, line_json, _) = append_record(
            &self.root,
            date,
            &self.device_id,
            record,
            self.config.episodic_shard_max_bytes,
        )?;

        // Re-index the virtual merged view for this date.
        self.bump_mutation_epoch();
        self.reindex_episodic_date(date)?;

        // Emit AppendEpisodic sync op.
        let sha = sha256_hex(line_json.as_bytes());
        self.sync_db.append_local_op(
            &rel_path,
            MemoryOpKind::AppendEpisodic,
            Some(sha),
            Some(line_json),
            None,
            None,
            now_ms(),
        )?;

        Ok(rel_path)
    }

    /// Indexes and syncs Markdown episodic entries that the host's post-session extractor already
    /// appended to `shard_path` (`episodic/YYYY-MM-DD/<device>.md` or
    /// `bots/<botId>/episodic/YYYY-MM-DD/<device>.md`): re-indexes the shard (the merged day view
    /// for shared shards) and, for synced shards, emits an `AppendEpisodic` op whose body is the
    /// appended Markdown so peers merge the same entries.
    pub fn record_local_episodic_append(
        &mut self,
        shard_path: &str,
        appended_markdown: &str,
    ) -> Result<(), MemoryError> {
        let info = classify_path(shard_path)?;
        if info.kind != MemoryFileKind::Episodic || !info.path.ends_with(".md") {
            return Err(MemoryError::InvalidPath {
                path: info.path,
                reason: "episodic append must target a Markdown episodic shard".to_owned(),
            });
        }
        self.bump_mutation_epoch();
        self.reindex_episodic_shard_path(&info.path)?;
        if info.synced && !appended_markdown.trim().is_empty() {
            let sha = sha256_hex(appended_markdown.as_bytes());
            self.sync_db.append_local_op(
                &info.path,
                MemoryOpKind::AppendEpisodic,
                Some(sha),
                Some(appended_markdown.to_owned()),
                None,
                None,
                now_ms(),
            )?;
        }
        Ok(())
    }

    /// Prunes expired `episodic/YYYY-MM-DD/` and `bots/<botId>/episodic/YYYY-MM-DD/` shards
    /// strictly older than `retention` (`30d` or `90d`), replacing each expired shard with a
    /// compact provenance stub, appending a whole-path deletion tombstone to `forgotten.jsonl`,
    /// emitting Pen 2 `Forget` + stub `Put` sync ops so peers converge without resurrecting raw
    /// entries, and reindexing affected dates/bot shards.
    pub fn prune_expired_episodic(
        &mut self,
        retention: MemoryEpisodicRetention,
        now: DateTime<Utc>,
    ) -> Result<PruneExpiredEpisodicResult, MemoryError> {
        let (retain_days, retention_label): (u64, &str) = match retention {
            MemoryEpisodicRetention::Never => return Ok(PruneExpiredEpisodicResult::default()),
            MemoryEpisodicRetention::Days30 => (30, "30d"),
            MemoryEpisodicRetention::Days90 => (90, "90d"),
        };
        let Some(cutoff) = now.date_naive().checked_sub_days(Days::new(retain_days)) else {
            return Ok(PruneExpiredEpisodicResult::default());
        };

        let candidates = collect_expired_episodic_shards(&self.root, cutoff)?;
        if candidates.is_empty() {
            return Ok(PruneExpiredEpisodicResult::default());
        }

        self.bump_mutation_epoch();
        let today = now.format("%Y-%m-%d").to_string();
        let now_ts = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let ts_ms = now.timestamp_millis().max(0) as u64;

        let mut result = PruneExpiredEpisodicResult::default();
        let mut touched_shared_dates: BTreeSet<String> = BTreeSet::new();

        for (rel_path, date_str, fname, is_bot_shard) in candidates {
            let Some(raw) = safe_read_to_string(&self.root, Path::new(&rel_path))? else {
                continue;
            };
            if is_pruned_stub(&raw) {
                continue;
            }
            let original_entries = if fname.ends_with(".jsonl") {
                raw.lines().filter(|l| !l.trim().is_empty()).count()
            } else {
                raw.lines()
                    .filter(|l| l.trim().starts_with("<!-- e:"))
                    .count()
                    .max(
                        raw.lines()
                            .filter(|l| {
                                let t = l.trim_start();
                                t.starts_with("- ") || t.starts_with("* ")
                            })
                            .count(),
                    )
            };

            let content_hash = sha256_hex(raw.as_bytes());
            let id_seed = format!("{rel_path}\n{content_hash}");
            let id_hash = sha256_hex(id_seed.as_bytes());
            let tombstone_id = format!("ret-{date_str}-{}", &id_hash[..12]);

            let stub = format!(
                "# Episodic Log — {date_str} (pruned {today})\n<!-- pruned:{today} retention:{retention_label} original_entries:{original_entries} -->\n- [pruned] Daily notes retired under {retention_label} retention policy; provenance stub preserved.\n"
            );

            let mut purged_devices = BTreeSet::new();
            purged_devices.insert(self.device_id.clone());

            let tombstone = ForgetTombstone {
                tombstone_id: tombstone_id.clone(),
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some(rel_path.clone()),
                page_id: None,
                salt: None,
                shingle_hashes: Vec::new(),
                redacted_label: Some(format!("[retention-pruned episodic shard {date_str}]")),
                content_sha256: Some(content_hash.clone()),
                hlc: None,
                origin: None,
                purged_devices,
                at: now_ts.clone(),
                actor: "memory-retention".to_owned(),
            };

            // 1. Purge any unACKed AppendEpisodic ops targeting this expired shard.
            let _ = self.sync_db.purge_for_tombstone(&tombstone)?;

            // 2. Emit Pen 2 whole-path Forget op so peers drop expired raw content and record
            //    anti-resurrection tombstone.
            let forget_op = self.sync_db.append_local_op(
                &rel_path,
                MemoryOpKind::Forget,
                Some(content_hash),
                None,
                Some(tombstone.to_target()),
                None,
                ts_ms,
            )?;

            // 3. Persist causally-stamped tombstone to `forgotten.jsonl`.
            let mut stamped = tombstone.redacted_for_disk();
            stamped.hlc = Some(forget_op.hlc);
            stamped.origin = Some(forget_op.origin.clone());
            let _ = append_tombstone(&self.root, &stamped)?;

            // 4. Write provenance stub atomically on disk.
            atomic_write(&self.root, Path::new(&rel_path), stub.as_bytes())?;

            // 5. Emit Pen 2 Put op carrying the provenance stub (chained onto `forget_op` so
            //    peers apply it conflict-free right after purging the expired shard).
            let stub_sha = sha256_hex(stub.as_bytes());
            let put_op = self.sync_db.append_local_op(
                &rel_path,
                MemoryOpKind::Put,
                Some(stub_sha.clone()),
                Some(stub),
                None,
                Some((forget_op.hlc, forget_op.origin)),
                ts_ms,
            )?;
            self.sync_db.set_lww(&LwwRecord {
                path: rel_path.clone(),
                hlc: put_op.hlc,
                origin: self.device_id.clone(),
                content_sha256: stub_sha,
                deleted: false,
            })?;

            if is_bot_shard {
                self.reindex_regular_file(&rel_path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&rel_path);
                }
            } else {
                touched_shared_dates.insert(date_str);
            }

            result.pruned_shards = result.pruned_shards.saturating_add(1);
            result.modified_paths.push(rel_path);
            result.tombstone_ids.push(tombstone_id);
        }

        for date in touched_shared_dates {
            self.reindex_episodic_date(&date)?;
            if self.vector_index.is_available()
                && let Ok(vpath) = episodic::virtual_logical_path(&date)
            {
                let _ = self.vector_index.remove_path(&vpath);
            }
        }

        result.modified_paths.sort();
        Ok(result)
    }

    /// Forgets and purges matching content across L1, scoped pages, episodic shards, conflicts,
    /// `.history/`, `.index/`, and unACKed sync journal/inbox ops. Emits a synced `Forget` op.
    /// ALWAYS allowed even when over the 64 MiB hard file budget!
    pub fn forget(&mut self, req: ForgetRequest) -> Result<MemoryForgetResult, MemoryError> {
        self.forget_with_bot_scope(req, BotPurgeScope::All)
    }

    /// Executes a permanent forget constrained by `bot_scope` so MCP callers cannot scrub or
    /// delete another bot's private `bots/<otherBotId>/*` files or history via unscoped selectors.
    pub fn forget_with_bot_scope(
        &mut self,
        req: ForgetRequest,
        bot_scope: BotPurgeScope<'_>,
    ) -> Result<MemoryForgetResult, MemoryError> {
        let path = match req.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => {
                let info = classify_path(p)?;
                Some(info.path)
            }
            None => None,
        };
        let memory_id = req
            .memory_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let sentence = req
            .sentence
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let source_id = req
            .source_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let existing_for_path = if let Some(ref p) = path {
            safe_read_to_string(&self.root, Path::new(p)).ok().flatten()
        } else {
            None
        };
        let is_whole_path =
            path.is_some() && memory_id.is_none() && sentence.is_none() && source_id.is_none();
        let content_sha256 = if is_whole_path {
            existing_for_path.as_ref().map(|c| sha256_hex(c.as_bytes()))
        } else {
            None
        };
        let page_id = path
            .as_deref()
            .zip(existing_for_path.as_deref())
            .map(|(p, c)| page_id_for_doc(p, c));

        let mut purged_devices = BTreeSet::new();
        purged_devices.insert(self.device_id.clone());

        let mut tombstone = ForgetTombstone {
            tombstone_id: format!("fg-{}", Uuid::new_v4().simple()),
            memory_id,
            sentence,
            source_id,
            path: path.clone(),
            page_id,
            salt: None,
            shingle_hashes: Vec::new(),
            redacted_label: None,
            content_sha256,
            hlc: None,
            origin: None,
            purged_devices,
            at: now_rfc3339(),
            actor: req.actor,
        };
        tombstone.populate_salted_shingles_from_sentence();

        if !tombstone.has_selector() {
            return Err(MemoryError::InvalidRequest(
                "forget requires at least one selector (memory_id, sentence, source_id, or path)"
                    .to_owned(),
            ));
        }

        // Keep forgets targeting strictly unsynced paths (`threads/*`, `projects/local-*`) local
        // so private thread/local paths and sentences never leak into synced `forgotten.jsonl` or
        // Pen 2 sync ops.
        let unsynced_path_target = path
            .as_deref()
            .is_some_and(|p| classify_path(p).is_ok_and(|info| !info.synced));

        let thread_scope = match req.caller_thread_id.as_deref() {
            Some(tid) => ThreadPurgeScope::OnlyThread(tid),
            None => ThreadPurgeScope::All,
        };
        let mut res = self.execute_forget_scoped(
            &tombstone,
            !unsynced_path_target,
            !unsynced_path_target,
            thread_scope,
            bot_scope,
            None,
            now_ms(),
        )?;

        // Forgetting a whole page forgets the whole logical page: every part and history page
        // existing now gets its own whole-path tombstone (own HLC and content hash), so each member
        // keeps the same causal checks as any page against delayed Puts, snapshots and newer
        // writes, and no content the page moved into a member survives the forget.
        if is_whole_path
            && let Some(main) = path.as_deref()
            && parts::member_page_path(main, parts::FamilyMember::History).is_some()
        {
            for (_, member) in parts::list_family_members(&self.root, main)? {
                let sub = self.forget_with_bot_scope(
                    ForgetRequest {
                        path: Some(member),
                        actor: tombstone.actor.clone(),
                        caller_thread_id: req.caller_thread_id.clone(),
                        ..ForgetRequest::default()
                    },
                    bot_scope,
                )?;
                res.removed_files.extend(sub.removed_files);
                res.updated_files.extend(sub.updated_files);
                res.scrubbed_history_entries = res
                    .scrubbed_history_entries
                    .saturating_add(sub.scrubbed_history_entries);
                res.purged_ops = res.purged_ops.saturating_add(sub.purged_ops);
                res.removed_conflicts = res.removed_conflicts.saturating_add(sub.removed_conflicts);
                res.noop &= sub.noop;
            }
        }
        Ok(res)
    }

    fn execute_forget(
        &mut self,
        tombstone: &ForgetTombstone,
        persist_tombstone: bool,
        emit_sync_op: bool,
        thread_scope: ThreadPurgeScope<'_>,
        remote_stamp: Option<(MemoryHlc, String)>,
        ts_ms: u64,
    ) -> Result<MemoryForgetResult, MemoryError> {
        self.execute_forget_scoped(
            tombstone,
            persist_tombstone,
            emit_sync_op,
            thread_scope,
            BotPurgeScope::All,
            remote_stamp,
            ts_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_forget_scoped(
        &mut self,
        tombstone: &ForgetTombstone,
        persist_tombstone: bool,
        emit_sync_op: bool,
        thread_scope: ThreadPurgeScope<'_>,
        bot_scope: BotPurgeScope<'_>,
        remote_stamp: Option<(MemoryHlc, String)>,
        ts_ms: u64,
    ) -> Result<MemoryForgetResult, MemoryError> {
        // 1. Determine if a remote/snapshot whole-path tombstone is superseded by a strictly newer
        // distinct local write (commutation: newer distinct Put wins over older whole-path Forget,
        // while exact forgotten content hash is always purged).
        let preserve_canonical_path: Option<String> = if !emit_sync_op
            && tombstone.is_whole_path_tombstone()
            && let Some(tp) = tombstone.path.as_deref()
        {
            let disk_matches_forgotten = tombstone.content_sha256.as_deref().is_some_and(|h| {
                safe_read_to_string(&self.root, Path::new(tp))
                    .ok()
                    .flatten()
                    .is_some_and(|c| sha256_hex(c.as_bytes()) == h)
            });
            if disk_matches_forgotten {
                None
            } else if let Some((del_hlc, ref del_origin)) = remote_stamp {
                match self.sync_db.get_lww(tp)? {
                    Some(cur)
                        if !cur.deleted
                            && crate::hlc::compare_hlc_origin(
                                &del_hlc,
                                del_origin,
                                &cur.hlc,
                                &cur.origin,
                            ) == std::cmp::Ordering::Less =>
                    {
                        Some(tp.to_owned())
                    }
                    _ => None,
                }
            } else if tombstone.content_sha256.is_some()
                && safe_read_to_string(&self.root, Path::new(tp))?.is_some()
            {
                // Snapshot replay of an historical whole-path tombstone whose forgotten hash
                // does not match the distinct file currently on disk.
                Some(tp.to_owned())
            } else {
                None
            }
        } else {
            None
        };

        // 2. Purge files, episodic shards, conflicts, and `.history/*.jsonl`
        let file_outcome = purge_files_and_history_with_bot_scope(
            &self.root,
            tombstone,
            thread_scope,
            bot_scope,
            preserve_canonical_path.as_deref(),
        )?;

        // 3. Update `.index/fts.sqlite` and `.index/bekko-vectors.*` immediately
        self.bump_mutation_epoch();
        for removed in &file_outcome.removed_files {
            self.index.remove_doc(removed)?;
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(removed);
            }
        }
        for updated in &file_outcome.updated_files {
            if !updated.starts_with("episodic/") {
                self.reindex_regular_file(updated)?;
            }
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(updated);
            }
        }
        for date in &file_outcome.touched_episodic_dates {
            self.reindex_episodic_date(date)?;
            if self.vector_index.is_available()
                && let Ok(vpath) = episodic::virtual_logical_path(date)
            {
                let _ = self.vector_index.remove_path(&vpath);
            }
        }

        // 4. Purge unACKed matching ops in `.sync/sync.sqlite` (sync_ops + sync_inbox)
        let purged_ops = self.sync_db.purge_for_tombstone(tombstone)?;

        // 5. Emit synced `MemoryOpKind::Forget` op so peers converge and purge too
        let stamp = if emit_sync_op {
            let target = tombstone.to_target();
            let op_path = tombstone
                .path
                .clone()
                .unwrap_or_else(|| FORGOTTEN_PATH.to_owned());
            let op = self.sync_db.append_local_op(
                &op_path,
                MemoryOpKind::Forget,
                tombstone.content_sha256.clone(),
                None,
                Some(target),
                None,
                ts_ms,
            )?;
            Some((op.hlc, op.origin))
        } else {
            remote_stamp
        };

        // 6. Persist redacted salted-shingle tombstone to `forgotten.jsonl` with causal stamp
        // (only for synced scope).
        if persist_tombstone {
            let mut stamped = tombstone.redacted_for_disk();
            stamped.purged_devices.insert(self.device_id.clone());
            if let Some((hlc, ref origin)) = stamp {
                stamped.hlc = Some(hlc);
                stamped.origin = Some(origin.clone());
            }
            let _ = append_tombstone(&self.root, &stamped)?;
        }

        // 6. Keep a causal `deleted = true` LWW tombstone record on removed synced paths so
        // pre-forget stale Puts arriving later are rejected while post-forget fresh Puts sync.
        if let Some((del_hlc, del_origin)) = stamp {
            let is_lww_tracked = |p: &str| {
                classify_path(p).is_ok_and(|info| {
                    info.synced
                        && (info.writable_by_edit
                            || (info.kind == MemoryFileKind::Episodic && !info.virtual_merged))
                })
            };
            let mut deleted_paths: BTreeSet<String> = file_outcome
                .removed_files
                .iter()
                .filter(|p| is_lww_tracked(p))
                .cloned()
                .collect();
            if tombstone.is_whole_path_tombstone()
                && let Some(tp) = tombstone.path.as_deref()
                && is_lww_tracked(tp)
            {
                deleted_paths.insert(tp.to_owned());
            }
            for p in deleted_paths {
                let should_stamp = match self.sync_db.get_lww(&p)? {
                    Some(cur) => {
                        crate::hlc::compare_hlc_origin(&del_hlc, &del_origin, &cur.hlc, &cur.origin)
                            != std::cmp::Ordering::Less
                    }
                    None => true,
                };
                if should_stamp {
                    self.sync_db.set_lww(&LwwRecord {
                        path: p,
                        hlc: del_hlc,
                        origin: del_origin.clone(),
                        content_sha256: String::new(),
                        deleted: true,
                    })?;
                }
            }
        }

        let noop = file_outcome.removed_files.is_empty()
            && file_outcome.updated_files.is_empty()
            && file_outcome.scrubbed_history_entries == 0
            && purged_ops == 0
            && file_outcome.removed_conflicts == 0;

        Ok(MemoryForgetResult {
            tombstone_id: tombstone.tombstone_id.clone(),
            removed_files: file_outcome.removed_files,
            updated_files: file_outcome.updated_files,
            scrubbed_history_entries: file_outcome.scrubbed_history_entries,
            purged_ops,
            removed_conflicts: file_outcome.removed_conflicts,
            noop,
        })
    }

    /// Hybrid memory search (v1): exact scan first, then FTS5 trigram BM25, Hangul-aware.
    pub fn search(&mut self, req: SearchRequest) -> Result<MemorySearchResult, MemoryError> {
        let docs = self.load_searchable_docs()?;
        run_hybrid_search(
            &req,
            &docs,
            &mut self.index,
            self.config.search_time_budget_ms,
            self.config.search_byte_budget,
        )
    }

    /// Memory v2 3-lane RRF hybrid search (`Exact/2-char Korean` + `FTS5` + `Bekko` semantic)
    /// with section weighting (`Current` ×1.0 vs `History` ×0.5) and absolute relevance gating.
    pub fn search_v2(
        &mut self,
        req: HybridSearchV2Request,
        embedder: Option<&dyn Embedder>,
    ) -> Result<HybridSearchV2Result, MemoryError> {
        let docs = self.load_searchable_docs()?;
        run_hybrid_search_v2(
            &req,
            &docs,
            &mut self.index,
            &self.vector_index,
            embedder,
            self.config.search_time_budget_ms,
            self.config.search_byte_budget,
        )
    }

    /// Runs several hybrid searches (e.g. a per-turn query plan) over ONE load of the searchable
    /// documents, so a multi-probe recall costs one disk scan instead of one per probe.
    pub fn search_v2_batch(
        &mut self,
        reqs: Vec<HybridSearchV2Request>,
        embedder: Option<&dyn Embedder>,
    ) -> Result<Vec<HybridSearchV2Result>, MemoryError> {
        let docs = self.load_searchable_docs()?;
        reqs.iter()
            .map(|req| {
                run_hybrid_search_v2(
                    req,
                    &docs,
                    &mut self.index,
                    &self.vector_index,
                    embedder,
                    self.config.search_time_budget_ms,
                    self.config.search_byte_budget,
                )
            })
            .collect()
    }

    /// Rebuilds `.index/fts.sqlite` from scratch from all Markdown files and virtual episodic views.
    pub fn rebuild_index(&mut self) -> Result<MemoryRebuildIndexResult, MemoryError> {
        let searchable = self.load_searchable_docs()?;
        let index_docs: Vec<IndexDoc> = searchable
            .into_iter()
            .map(|d| IndexDoc {
                bytes: d.content.len() as u64,
                path: d.path,
                kind: kind_to_str(d.kind).to_owned(),
                revision: d.revision,
                updated_at: d.updated_at,
                content: d.content,
            })
            .collect();
        let (indexed_files, duration_ms) = self.index.rebuild(&index_docs)?;
        let index_state = self.index.state();
        Ok(MemoryRebuildIndexResult {
            indexed_files,
            duration_ms,
            index_state,
        })
    }

    /// Snapshots all searchable Markdown chunks for unlocked out-of-band semantic embedding.
    pub fn collect_vector_chunks(&self) -> Result<Vec<crate::chunker::MemoryChunk>, MemoryError> {
        let searchable = self.load_searchable_docs()?;
        let mut all_chunks = Vec::new();
        for doc in &searchable {
            all_chunks.extend(chunk_markdown_doc(&doc.path, doc.kind, &doc.content));
        }
        Ok(all_chunks)
    }

    /// Commits an in-memory built [`VectorIndex`] to disk and installs it ONLY if no store
    /// mutation (`forget`, `write`, `remove`, `revert`, `sync`, etc.) happened since
    /// `expected_epoch`. Returns `Ok(None)` without touching disk or memory if superseded.
    pub fn commit_rebuilt_vector_index(
        &mut self,
        expected_epoch: u64,
        mut index: VectorIndex,
    ) -> Result<Option<u32>, MemoryError> {
        if self.mutation_epoch != expected_epoch {
            return Ok(None);
        }
        index.commit_to_disk()?;
        let count = index.chunk_count();
        self.vector_index = index;
        Ok(Some(count))
    }

    /// Rebuilds the delete-safe `.index/bekko-vectors.{bin,meta.json}` semantic index from all
    /// Markdown documents using `embedder`. Returns the number of indexed chunks.
    pub fn rebuild_vector_index(&mut self, embedder: &dyn Embedder) -> Result<u32, MemoryError> {
        let all_chunks = self.collect_vector_chunks()?;
        self.vector_index.rebuild(&all_chunks, embedder)
    }

    /// Rebuilds both `.index/fts.sqlite` and (when `embedder` is ready) `.index/bekko-vectors.*`.
    pub fn rebuild_all_indexes(
        &mut self,
        embedder: Option<&dyn Embedder>,
    ) -> Result<(MemoryRebuildIndexResult, u32), MemoryError> {
        let fts_res = self.rebuild_index()?;
        let vec_chunks = if let Some(emb) = embedder
            && emb.is_ready()
        {
            self.rebuild_vector_index(emb)?
        } else {
            0
        };
        Ok((fts_res, vec_chunks))
    }

    /// Extracts provenance source references (`src:<id>`) cited in `path`.
    pub fn read_sources(&self, path: &str) -> Result<MemorySourceResult, MemoryError> {
        let doc = self.read_file(path, false)?;
        let mut sources = Vec::new();
        let mut seen: BTreeSet<(String, u32)> = BTreeSet::new();
        let lines: Vec<&str> = doc.content.lines().collect();

        for (idx, line) in lines.iter().enumerate() {
            let line_no = (idx + 1) as u32;
            for src_id in extract_source_ids(line) {
                if !seen.insert((src_id.clone(), line_no)) {
                    continue;
                }
                let (thread_id, message_id) = split_source_id(&src_id);
                let excerpt_line = if line.trim().starts_with("<!--") {
                    lines.get(idx + 1).copied().unwrap_or(line)
                } else {
                    line
                };
                sources.push(MemorySourceRef {
                    source_id: src_id,
                    thread_id,
                    message_id,
                    line: Some(line_no),
                    excerpt: Some(excerpt_line.trim().chars().take(240).collect()),
                });
            }
        }

        Ok(MemorySourceResult {
            path: doc.path,
            revision: doc.revision,
            sources,
        })
    }

    /// Builds the bounded L1 injection block (v1 compatibility: `<= 60 lines`, `<= 2500 chars`).
    pub fn build_l1_context_block(&self) -> Result<Option<String>, MemoryError> {
        context::build_l1_context_block(&self.root)
    }

    /// Builds the Memory v2 frozen L1 system block with independent budgets (`USER.md` 2,000c,
    /// `MEMORY.md` 2,500c, `bots/<botId>/MEMORY.md` 2,000c), excluding `TAXONOMY.md`.
    pub fn build_l1_context_v2(
        &self,
        opts: &L1ContextV2Options,
    ) -> Result<Option<L1ContextV2Result>, MemoryError> {
        context::build_l1_context_v2(&self.root, opts)
    }

    /// Builds a wire-ready Effective Prompt Preview from the exact options a session uses.
    pub fn effective_prompt_preview_with(
        &self,
        opts: &L1ContextV2Options,
    ) -> Result<MemoryEffectivePromptPreview, MemoryError> {
        context::build_effective_prompt_preview(&self.root, opts)
    }

    /// Builds a wire-ready Effective Prompt Preview for shared or per-bot scope.
    pub fn effective_prompt_preview(
        &self,
        bot_id: Option<&str>,
        exclude_shared_memory: bool,
    ) -> Result<MemoryEffectivePromptPreview, MemoryError> {
        context::build_effective_prompt_preview(
            &self.root,
            &L1ContextV2Options {
                bot_id: bot_id.map(str::to_owned),
                exclude_shared_memory,
                ..Default::default()
            },
        )
    }

    // -------------------------------------------------------------------------
    // Pen 2 Multi-Device Sync Engine API
    // -------------------------------------------------------------------------

    pub fn version_vector(&self) -> Result<MemoryVersionVector, MemoryError> {
        self.sync_db.version_vector()
    }

    pub fn floor_vector(&self) -> Result<MemoryVersionVector, MemoryError> {
        self.sync_db.floor_vector()
    }

    pub fn snapshot_needed(&self) -> Result<bool, MemoryError> {
        self.sync_db.snapshot_needed()
    }

    pub fn ops_since(
        &self,
        peer_vector: &MemoryVersionVector,
        max_ops: usize,
        max_bytes: usize,
    ) -> Result<(Vec<MemorySyncOp>, bool), MemoryError> {
        self.sync_db.ops_since(peer_vector, max_ops, max_bytes)
    }

    pub fn record_peer_ack(
        &mut self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        vector: &MemoryVersionVector,
        now_ms: u64,
    ) -> Result<GcOutcome, MemoryError> {
        self.sync_db
            .record_peer_ack(peer_device_id, node_id, name, vector, now_ms)
    }

    pub fn upsert_peer_status(
        &self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        state: MemorySyncPeerState,
        now_ms: u64,
        last_error: Option<&str>,
    ) -> Result<(), MemoryError> {
        self.sync_db
            .upsert_peer_status(peer_device_id, node_id, name, state, now_ms, last_error)
    }

    /// Applies a batch of remote sync operations in deterministic HLC/LWW order.
    ///
    /// - Out-of-order ops for a given `origin` (`seq > expected`) are buffered in `sync_inbox`
    ///   (subject to 4096 ops / 8 MiB / 1024 per origin / 1h TTL caps).
    /// - Contiguous ops apply immediately, then drain any newly unblocked inbox ops for that origin.
    /// - LWW conflicts between distinct origins are preserved deterministically at
    ///   `conflicts/<pathSlug>/<hlcMs>-<hlcC>-<deviceId>.md`.
    /// - `Forget` commutes with `Put` in both delivery orders.
    /// - Third-party origin ops are stored in `sync_ops` for store-and-forward relay to other peers.
    pub fn apply_remote_ops(
        &mut self,
        ops: &[MemorySyncOp],
        ts_ms: u64,
    ) -> Result<ApplyBatchOutcome, MemoryError> {
        let mut outcome = ApplyBatchOutcome::default();
        let mut mutations = DiskMutationTracker::default();
        let _ = self.sync_db.prune_expired_inbox(ts_ms)?;

        // Sort incoming batch deterministically by (hlc.ms, hlc.c, origin, seq).
        let mut ordered: Vec<&MemorySyncOp> = ops.iter().collect();
        ordered.sort_by(|a, b| {
            a.hlc
                .ms
                .cmp(&b.hlc.ms)
                .then_with(|| a.hlc.c.cmp(&b.hlc.c))
                .then_with(|| a.origin.cmp(&b.origin))
                .then_with(|| a.seq.cmp(&b.seq))
        });

        for op in ordered {
            self.sync_db.observe_hlc(&op.hlc, ts_ms)?;

            let vv = self.sync_db.version_vector()?;
            let floor = self.sync_db.floor_vector()?;
            let current_seq = vv.get(&op.origin).max(floor.get(&op.origin));

            if op.seq <= current_seq {
                outcome.duplicate_ops = outcome.duplicate_ops.saturating_add(1);
                continue;
            }

            if op.seq > current_seq.saturating_add(1) {
                match self.sync_db.buffer_inbox_op(op, ts_ms)? {
                    InboxInsertResult::Buffered => {
                        outcome.buffered_ops = outcome.buffered_ops.saturating_add(1);
                    }
                    InboxInsertResult::Duplicate => {
                        outcome.duplicate_ops = outcome.duplicate_ops.saturating_add(1);
                    }
                    InboxInsertResult::DroppedCapExceeded => {
                        outcome.dropped_ops = outcome.dropped_ops.saturating_add(1);
                    }
                }
                continue;
            }

            // Contiguous op: apply now, then drain any newly contiguous inbox ops for `op.origin`.
            let (conflicts, rejected) =
                self.apply_single_contiguous_op(op, ts_ms, &mut mutations)?;
            if rejected {
                outcome.dropped_ops = outcome.dropped_ops.saturating_add(1);
            } else {
                outcome.applied_ops = outcome.applied_ops.saturating_add(1);
            }
            outcome.conflicts_created = outcome.conflicts_created.saturating_add(conflicts);

            let mut next_seq = op.seq.saturating_add(1);
            while let Some(buffered) = self.sync_db.pop_ready_inbox_op(&op.origin, next_seq)? {
                let (c, buf_rejected) =
                    self.apply_single_contiguous_op(&buffered, ts_ms, &mut mutations)?;
                if buf_rejected {
                    outcome.dropped_ops = outcome.dropped_ops.saturating_add(1);
                } else {
                    outcome.applied_ops = outcome.applied_ops.saturating_add(1);
                }
                outcome.conflicts_created = outcome.conflicts_created.saturating_add(c);
                next_seq = next_seq.saturating_add(1);
            }
        }

        outcome.snapshot_needed = self.sync_db.snapshot_needed()?;
        let (written_paths, removed_paths) = mutations.into_sorted_vecs();
        outcome.written_paths = written_paths;
        outcome.removed_paths = removed_paths;
        Ok(outcome)
    }

    fn existing_file_bytes(&self, rel_path: &str) -> Result<u64, MemoryError> {
        Ok(safe_read_to_string(&self.root, Path::new(rel_path))?.map_or(0, |s| s.len() as u64))
    }

    /// Validates remote sync / snapshot content before touching disk or FTS5:
    /// enforces secret/PII scanning, per-file size caps (`file_cap_for` & `info.max_bytes`),
    /// conflict-file count cap, and store-wide `files_hard_bytes` budget.
    fn validate_remote_write(
        &self,
        info: &MemoryPathInfo,
        content: &str,
        existing_bytes: u64,
    ) -> Result<bool, MemoryError> {
        if scan_for_secrets(content).is_err() {
            return Ok(false);
        }
        let cap = self.file_cap_for(info).min(info.max_bytes);
        if content.len() > cap {
            return Ok(false);
        }
        if info.kind == MemoryFileKind::Conflict && existing_bytes == 0 {
            let conflict_count: usize = self
                .collect_conflicts_by_slug()?
                .values()
                .map(Vec::len)
                .sum();
            if conflict_count >= MAX_REMOTE_CONFLICT_FILES {
                return Ok(false);
            }
        }
        match check_file_write_budget(
            &self.root,
            existing_bytes,
            content.len() as u64,
            self.config.files_hard_bytes,
        ) {
            Ok(()) => Ok(true),
            Err(MemoryError::BudgetExceeded { .. }) => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn write_remote_conflict_file(
        &mut self,
        conflict_path: &str,
        content: &str,
        extra_reserved_bytes: u64,
        reindex: bool,
        mutations: &mut DiskMutationTracker,
    ) -> Result<bool, MemoryError> {
        let Ok(cinfo) = classify_path(conflict_path) else {
            return Ok(false);
        };
        if !cinfo.synced || cinfo.kind != MemoryFileKind::Conflict {
            return Ok(false);
        }
        let existing_bytes = self.existing_file_bytes(&cinfo.path)?;
        if !self.validate_remote_write(&cinfo, content, existing_bytes)? {
            return Ok(false);
        }
        let growth = (content.len() as u64).saturating_sub(existing_bytes);
        if extra_reserved_bytes > 0 && growth > 0 {
            let current_total = crate::budget::total_memory_files_bytes(&self.root)?;
            if current_total
                .saturating_add(growth)
                .saturating_add(extra_reserved_bytes)
                > self.config.files_hard_bytes
            {
                return Ok(false);
            }
        }
        atomic_write(&self.root, Path::new(&cinfo.path), content.as_bytes())?;
        if reindex {
            self.reindex_regular_file(&cinfo.path)?;
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(&cinfo.path);
            }
        }
        mutations.record_write(cinfo.path);
        Ok(true)
    }

    fn apply_remote_episodic_merge(
        &mut self,
        info: &MemoryPathInfo,
        filtered: &str,
        reindex: bool,
        mutations: &mut DiskMutationTracker,
    ) -> Result<bool, MemoryError> {
        if scan_for_secrets(filtered).is_err() {
            return Ok(false);
        }
        let cap = self.file_cap_for(info).min(info.max_bytes);
        if filtered.len() > cap {
            return Ok(false);
        }
        let existing_bytes = self.existing_file_bytes(&info.path)?;
        let current_total = crate::budget::total_memory_files_bytes(&self.root)?;
        let other_files_bytes = current_total.saturating_sub(existing_bytes);
        let budget_room = self
            .config
            .files_hard_bytes
            .saturating_sub(other_files_bytes);
        let effective_shard_cap = (cap as u64).min(budget_room.max(existing_bytes)) as usize;
        match merge_shard_lines(&self.root, &info.path, filtered, effective_shard_cap) {
            Ok(changed) => {
                if changed {
                    mutations.record_write(info.path.clone());
                }
                if reindex {
                    self.reindex_episodic_shard_path(&info.path)?;
                }
                Ok(true)
            }
            Err(MemoryError::FileTooLarge { .. } | MemoryError::BudgetExceeded { .. }) => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn apply_single_contiguous_op(
        &mut self,
        op: &MemorySyncOp,
        ts_ms: u64,
        mutations: &mut DiskMutationTracker,
    ) -> Result<(u32, bool), MemoryError> {
        // Even an early error after a disk mutation must invalidate an in-flight rebuild.
        self.bump_mutation_epoch();
        let mut conflicts_created: u32 = 0;
        let mut rejected = false;

        match op.kind {
            MemoryOpKind::Forget => {
                if let Some(target) = &op.forget_target {
                    let mut tombstone = ForgetTombstone::from_target(
                        target,
                        crate::io::ms_to_rfc3339(op.hlc.ms.max(ts_ms)),
                        format!("sync:{}", op.origin),
                    );
                    tombstone.content_sha256 = op.content_sha256.clone();
                    if tombstone.has_selector() {
                        let forget_res = self.execute_forget(
                            &tombstone,
                            true,
                            false,
                            ThreadPurgeScope::None,
                            Some((op.hlc, op.origin.clone())),
                            ts_ms,
                        )?;
                        for path in forget_res.updated_files {
                            mutations.record_write(path);
                        }
                        for path in forget_res.removed_files {
                            mutations.record_remove(path);
                        }
                    }
                }
            }
            MemoryOpKind::AppendEpisodic => {
                if let Ok(info) = classify_path(&op.path)
                    && info.synced
                    && info.kind == MemoryFileKind::Episodic
                    && !info.virtual_merged
                    && let Some(body) = &op.body
                {
                    let tombstones = read_tombstones(&self.root)?;
                    let superseded = is_superseded_by_whole_path_tombstone(
                        &tombstones,
                        &info.path,
                        &op.hlc,
                        &op.origin,
                    );
                    let already_pruned = safe_read_to_string(&self.root, Path::new(&info.path))?
                        .is_some_and(|existing| is_pruned_stub(&existing));
                    if !superseded && !already_pruned {
                        if scan_for_secrets(body).is_err() {
                            rejected = true;
                        } else {
                            // Filter out any lines matching existing forget tombstones.
                            let filtered = filter_episodic_lines_against_tombstones(
                                body,
                                &info.path,
                                &tombstones,
                            );
                            if !filtered.is_empty()
                                && !self.apply_remote_episodic_merge(
                                    &info, &filtered, true, mutations,
                                )?
                            {
                                rejected = true;
                            }
                        }
                    }
                }
            }
            MemoryOpKind::Conflict => {
                if let Ok(info) = classify_path(&op.path)
                    && info.synced
                    && info.kind == MemoryFileKind::Conflict
                    && let Some(body) = &op.body
                {
                    let tombstones = read_tombstones(&self.root)?;
                    if let Some(clean) =
                        scrub_content_against_tombstones(&tombstones, &info.path, body)
                        && !self
                            .write_remote_conflict_file(&info.path, &clean, 0, true, mutations)?
                    {
                        rejected = true;
                    }
                }
            }
            MemoryOpKind::Put | MemoryOpKind::Delete => {
                if let Ok(info) = classify_path(&op.path) {
                    let is_pruned_episodic_stub_put = op.kind == MemoryOpKind::Put
                        && info.kind == MemoryFileKind::Episodic
                        && !info.virtual_merged
                        && op.body.as_deref().is_some_and(is_pruned_stub);
                    if info.synced && (info.writable_by_edit || is_pruned_episodic_stub_put) {
                        let tombstones = read_tombstones(&self.root)?;
                        let is_delete = op.kind == MemoryOpKind::Delete;
                        let pre_forget_stale = !is_delete
                            && is_superseded_by_whole_path_tombstone(
                                &tombstones,
                                &info.path,
                                &op.hlc,
                                &op.origin,
                            );
                        let incoming_clean = if is_delete || pre_forget_stale {
                            None
                        } else {
                            let raw_body = op.body.as_deref().unwrap_or("");
                            scrub_content_against_tombstones(&tombstones, &info.path, raw_body)
                        };

                        // If tombstoned completely or causally older than a whole-path forget,
                        // Forget wins over Put (commutation).
                        if !is_delete && incoming_clean.is_none() {
                            // Still advance vector below; do not resurrect content or create conflicts.
                        } else {
                            let incoming_deleted = is_delete || incoming_clean.is_none();
                            let incoming_body = incoming_clean.unwrap_or_default();
                            let content_violates_policy = !incoming_deleted
                                && (scan_for_secrets(&incoming_body).is_err()
                                    || incoming_body.len()
                                        > self.file_cap_for(&info).min(info.max_bytes));
                            if content_violates_policy {
                                rejected = true;
                            } else {
                                let existing_bytes = self.existing_file_bytes(&info.path)?;
                                let incoming_sha = if incoming_deleted {
                                    String::new()
                                } else {
                                    sha256_hex(incoming_body.as_bytes())
                                };
                                let existing_lww = self.sync_db.get_lww(&info.path)?;
                                let incoming_base =
                                    op.base_hlc.as_ref().zip(op.base_origin.as_deref());
                                let decision = resolve_lww(
                                    &info.path,
                                    existing_lww.as_ref(),
                                    &op.hlc,
                                    &op.origin,
                                    &incoming_sha,
                                    incoming_deleted,
                                    incoming_base,
                                );

                                match decision {
                                    LwwDecision::IgnoreStale => {}
                                    LwwDecision::AcceptNoConflict => {
                                        if !incoming_deleted
                                            && !self.validate_remote_write(
                                                &info,
                                                &incoming_body,
                                                existing_bytes,
                                            )?
                                        {
                                            rejected = true;
                                        } else {
                                            self.install_canonical_state(
                                                &info,
                                                incoming_deleted,
                                                &incoming_body,
                                                op.hlc,
                                                &op.origin,
                                                &incoming_sha,
                                                mutations,
                                            )?;
                                        }
                                    }
                                    LwwDecision::IncomingWinsWithConflict {
                                        loser_conflict_path,
                                    } => {
                                        if !incoming_deleted
                                            && !self.validate_remote_write(
                                                &info,
                                                &incoming_body,
                                                existing_bytes,
                                            )?
                                        {
                                            rejected = true;
                                        } else {
                                            let canonical_growth = if incoming_deleted {
                                                0
                                            } else {
                                                (incoming_body.len() as u64)
                                                    .saturating_sub(existing_bytes)
                                            };
                                            if !is_pruned_episodic_stub_put
                                                && let Some(prev_content) = safe_read_to_string(
                                                    &self.root,
                                                    Path::new(&info.path),
                                                )?
                                                && let Some(clean_loser) =
                                                    scrub_content_against_tombstones(
                                                        &tombstones,
                                                        &loser_conflict_path,
                                                        &prev_content,
                                                    )
                                                && self.write_remote_conflict_file(
                                                    &loser_conflict_path,
                                                    &clean_loser,
                                                    canonical_growth,
                                                    true,
                                                    mutations,
                                                )?
                                            {
                                                conflicts_created =
                                                    conflicts_created.saturating_add(1);
                                            }
                                            self.install_canonical_state(
                                                &info,
                                                incoming_deleted,
                                                &incoming_body,
                                                op.hlc,
                                                &op.origin,
                                                &incoming_sha,
                                                mutations,
                                            )?;
                                        }
                                    }
                                    LwwDecision::ExistingWinsWithConflict {
                                        loser_conflict_path,
                                    } => {
                                        if !is_pruned_episodic_stub_put && !incoming_deleted {
                                            if self.write_remote_conflict_file(
                                                &loser_conflict_path,
                                                &incoming_body,
                                                0,
                                                true,
                                                mutations,
                                            )? {
                                                conflicts_created =
                                                    conflicts_created.saturating_add(1);
                                            } else {
                                                rejected = true;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Advance causal version vector for `op.origin` even when rejected so sync never wedges.
        self.sync_db.advance_version_vector(&op.origin, op.seq)?;

        // Store third-party op in `sync_ops` for store-and-forward relay only when accepted.
        if !rejected && op.origin != self.device_id {
            self.sync_db.store_relay_op(op, ts_ms)?;
        }

        Ok((conflicts_created, rejected))
    }

    #[allow(clippy::too_many_arguments)]
    fn install_canonical_state(
        &mut self,
        info: &MemoryPathInfo,
        deleted: bool,
        body: &str,
        hlc: MemoryHlc,
        origin: &str,
        sha: &str,
        mutations: &mut DiskMutationTracker,
    ) -> Result<(), MemoryError> {
        self.bump_mutation_epoch();
        if deleted {
            let _ = atomic_remove(&self.root, Path::new(&info.path))?;
            if info.kind == MemoryFileKind::Episodic && !info.virtual_merged {
                self.reindex_episodic_shard_path(&info.path)?;
            } else {
                self.index.remove_doc(&info.path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
            }
            mutations.record_remove(info.path.clone());
        } else {
            let existing_bytes = self.existing_file_bytes(&info.path)?;
            if !self.validate_remote_write(info, body, existing_bytes)? {
                return Ok(());
            }
            atomic_write(&self.root, Path::new(&info.path), body.as_bytes())?;
            if info.kind == MemoryFileKind::Episodic && !info.virtual_merged {
                self.reindex_episodic_shard_path(&info.path)?;
            } else {
                self.reindex_regular_file(&info.path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
            }
            mutations.record_write(info.path.clone());
        }
        if self.vector_index.is_available() {
            let _ = self.vector_index.remove_path(&info.path);
        }
        self.sync_db.set_lww(&LwwRecord {
            path: info.path.clone(),
            hlc,
            origin: origin.to_owned(),
            content_sha256: sha.to_owned(),
            deleted,
        })?;
        Ok(())
    }

    /// Builds a chunked full snapshot of all synced memory files + `forgotten.jsonl` + version vector.
    pub fn build_snapshot(
        &self,
        max_chunk_bytes: usize,
    ) -> Result<Vec<MemorySnapshotChunkData>, MemoryError> {
        let max_chunk_bytes = max_chunk_bytes.max(64 * 1024);
        let vector = self.sync_db.version_vector()?;
        let forgotten_lines = read_forgotten_lines(&self.root)?;
        let lww_map: BTreeMap<String, LwwRecord> = self
            .sync_db
            .list_lww()?
            .into_iter()
            .map(|r| (r.path.clone(), r))
            .collect();

        let mut all_files: Vec<MemorySnapshotFile> = Vec::new();
        let mut total_bytes: u64 = forgotten_lines.iter().map(|l| l.len() as u64 + 1).sum();

        for rel_path in self.collect_synced_disk_paths()? {
            let Some(content) = safe_read_to_string(&self.root, Path::new(&rel_path))? else {
                continue;
            };
            total_bytes = total_bytes.saturating_add(content.len() as u64);
            if total_bytes > self.config.snapshot_max_bytes {
                return Err(MemoryError::SnapshotTooLarge {
                    bytes: total_bytes,
                    max_bytes: self.config.snapshot_max_bytes,
                });
            }
            let revision = revision_for(content.as_bytes());
            let (hlc, origin) = lww_map
                .get(&rel_path)
                .map(|r| (r.hlc, r.origin.clone()))
                .unwrap_or_else(|| (MemoryHlc { ms: now_ms(), c: 0 }, self.device_id.clone()));
            all_files.push(MemorySnapshotFile {
                path: rel_path,
                hlc,
                origin,
                revision,
                content,
            });
        }

        if all_files.is_empty() {
            return Ok(vec![MemorySnapshotChunkData {
                seq: 0,
                total_chunks: 1,
                files: Vec::new(),
                forgotten_lines,
                vector,
            }]);
        }

        let mut chunks: Vec<Vec<MemorySnapshotFile>> = Vec::new();
        let mut current: Vec<MemorySnapshotFile> = Vec::new();
        let mut cur_bytes: usize = 0;

        for file in all_files {
            let fbytes = file.content.len() + file.path.len() + 128;
            if !current.is_empty() && cur_bytes.saturating_add(fbytes) > max_chunk_bytes {
                chunks.push(std::mem::take(&mut current));
                cur_bytes = 0;
            }
            cur_bytes = cur_bytes.saturating_add(fbytes);
            current.push(file);
        }
        if !current.is_empty() {
            chunks.push(current);
        }

        let total_chunks = chunks.len() as u32;
        let out = chunks
            .into_iter()
            .enumerate()
            .map(|(i, files)| MemorySnapshotChunkData {
                seq: i as u32,
                total_chunks,
                files,
                forgotten_lines: if i == 0 {
                    forgotten_lines.clone()
                } else {
                    Vec::new()
                },
                vector: vector.clone(),
            })
            .collect();
        Ok(out)
    }

    /// Applies a complete single-shot snapshot (convenience wrapper over [`Self::apply_snapshot_chunk`]).
    pub fn apply_snapshot(
        &mut self,
        files: &[MemorySnapshotFile],
        forgotten_lines: &[String],
        vector: &MemoryVersionVector,
        ts_ms: u64,
    ) -> Result<ApplySnapshotOutcome, MemoryError> {
        self.apply_snapshot_chunk(files, forgotten_lines, vector, true, ts_ms)
    }

    /// Applies one snapshot chunk. Only when `is_final` is `true` (after the last chunk arrives)
    /// are the version/floor vectors committed, `snapshot_needed` cleared, and the FTS5 index
    /// rebuilt — preventing data loss on mid-transfer drops and avoiding quadratic rebuilds.
    ///
    /// Returns [`ApplySnapshotOutcome`] containing every relative path written or removed on disk
    /// so the host watcher can suppress self-echo cleanly.
    pub fn apply_snapshot_chunk(
        &mut self,
        files: &[MemorySnapshotFile],
        forgotten_lines: &[String],
        vector: &MemoryVersionVector,
        is_final: bool,
        ts_ms: u64,
    ) -> Result<ApplySnapshotOutcome, MemoryError> {
        let mut mutations = DiskMutationTracker::default();
        let mut conflicts_created: u32 = 0;

        // 1. Merge and enforce any new forget tombstones first.
        self.bump_mutation_epoch();
        let newly_added = merge_forgotten_lines(&self.root, forgotten_lines)?;
        for ts in &newly_added {
            let stamp = ts.hlc.zip(ts.origin.clone());
            let forget_res =
                self.execute_forget(ts, false, false, ThreadPurgeScope::None, stamp, ts_ms)?;
            for path in forget_res.updated_files {
                mutations.record_write(path);
            }
            for path in forget_res.removed_files {
                mutations.record_remove(path);
            }
        }
        let all_tombstones = read_tombstones(&self.root)?;

        // 2. Apply every synced snapshot file deterministically via LWW / episodic merge.
        for file in files {
            self.sync_db.observe_hlc(&file.hlc, ts_ms)?;
            let Ok(info) = classify_path(&file.path) else {
                continue;
            };
            if !info.synced {
                continue;
            }
            let is_episodic_shard = info.kind == MemoryFileKind::Episodic && !info.virtual_merged;
            let is_pruned_episodic_stub = is_episodic_shard && is_pruned_stub(&file.content);

            if is_episodic_shard && !is_pruned_episodic_stub {
                let superseded = is_superseded_by_whole_path_tombstone(
                    &all_tombstones,
                    &info.path,
                    &file.hlc,
                    &file.origin,
                );
                let already_pruned = safe_read_to_string(&self.root, Path::new(&info.path))?
                    .is_some_and(|existing| is_pruned_stub(&existing));
                if !superseded && !already_pruned {
                    let filtered = filter_episodic_lines_against_tombstones(
                        &file.content,
                        &info.path,
                        &all_tombstones,
                    );
                    if !filtered.is_empty() {
                        let _ = self.apply_remote_episodic_merge(
                            &info,
                            &filtered,
                            false,
                            &mut mutations,
                        )?;
                    }
                }
                continue;
            }

            if is_superseded_by_whole_path_tombstone(
                &all_tombstones,
                &info.path,
                &file.hlc,
                &file.origin,
            ) {
                continue;
            }

            let Some(clean) =
                scrub_content_against_tombstones(&all_tombstones, &info.path, &file.content)
            else {
                continue;
            };

            if info.kind == MemoryFileKind::Conflict {
                let _ =
                    self.write_remote_conflict_file(&info.path, &clean, 0, false, &mut mutations)?;
                continue;
            }

            if scan_for_secrets(&clean).is_err()
                || clean.len() > self.file_cap_for(&info).min(info.max_bytes)
            {
                continue;
            }

            let existing_bytes = self.existing_file_bytes(&info.path)?;
            let sha = sha256_hex(clean.as_bytes());
            let existing_lww = self.sync_db.get_lww(&info.path)?;
            match resolve_lww(
                &info.path,
                existing_lww.as_ref(),
                &file.hlc,
                &file.origin,
                &sha,
                false,
                None,
            ) {
                LwwDecision::IgnoreStale => {}
                LwwDecision::AcceptNoConflict => {
                    if !self.validate_remote_write(&info, &clean, existing_bytes)? {
                        continue;
                    }
                    atomic_write(&self.root, Path::new(&info.path), clean.as_bytes())?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: file.hlc,
                        origin: file.origin.clone(),
                        content_sha256: sha,
                        deleted: false,
                    })?;
                    mutations.record_write(info.path);
                }
                LwwDecision::IncomingWinsWithConflict {
                    loser_conflict_path,
                } => {
                    if !self.validate_remote_write(&info, &clean, existing_bytes)? {
                        continue;
                    }
                    let canonical_growth = (clean.len() as u64).saturating_sub(existing_bytes);
                    if !is_pruned_episodic_stub
                        && let Some(prev) = safe_read_to_string(&self.root, Path::new(&info.path))?
                        && let Some(clean_loser) = scrub_content_against_tombstones(
                            &all_tombstones,
                            &loser_conflict_path,
                            &prev,
                        )
                        && self.write_remote_conflict_file(
                            &loser_conflict_path,
                            &clean_loser,
                            canonical_growth,
                            false,
                            &mut mutations,
                        )?
                    {
                        conflicts_created = conflicts_created.saturating_add(1);
                    }
                    atomic_write(&self.root, Path::new(&info.path), clean.as_bytes())?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: file.hlc,
                        origin: file.origin.clone(),
                        content_sha256: sha,
                        deleted: false,
                    })?;
                    mutations.record_write(info.path);
                }
                LwwDecision::ExistingWinsWithConflict {
                    loser_conflict_path,
                } => {
                    if !is_pruned_episodic_stub
                        && self.write_remote_conflict_file(
                            &loser_conflict_path,
                            &clean,
                            0,
                            false,
                            &mut mutations,
                        )?
                    {
                        conflicts_created = conflicts_created.saturating_add(1);
                    }
                }
            }
        }

        // 3. Commit version/floor vectors and rebuild FTS5 ONCE after the final chunk arrives.
        if is_final {
            self.sync_db.apply_snapshot_vector(vector)?;
            let _ = self.rebuild_index()?;
        }
        let (written_paths, removed_paths) = mutations.into_sorted_vecs();
        Ok(ApplySnapshotOutcome {
            conflicts_created,
            written_paths,
            removed_paths,
        })
    }

    /// Runs journal GC, inbox expiry pruning, history trimming, and SQLite incremental vacuum.
    pub fn gc_and_compact(&mut self, ts_ms: u64) -> Result<MemoryCompactResult, MemoryError> {
        let ack_gc = self.sync_db.gc_acked_ops(ts_ms)?;
        let cap_gc = self.sync_db.enforce_journal_cap(ts_ms)?;
        let (inbox_pruned_ops, inbox_reclaimed) = self.sync_db.prune_expired_inbox(ts_ms)?;
        let (history_trimmed_entries, history_reclaimed) = trim_all_history_with_global_cap(
            &self.root,
            self.config.history_max_versions,
            self.config.history_max_bytes_per_file,
            self.config.history_global_max_bytes,
        )?;
        self.sync_db.run_incremental_vacuum_with_checkpoint(true)?;
        self.index.maintain(true);

        let journal_deleted_ops = ack_gc
            .ack_deleted_ops
            .saturating_add(cap_gc.ack_deleted_ops)
            .saturating_add(cap_gc.cap_evicted_ops);
        let reclaimed_bytes = ack_gc
            .reclaimed_bytes
            .saturating_add(cap_gc.reclaimed_bytes)
            .saturating_add(inbox_reclaimed)
            .saturating_add(history_reclaimed);

        let budget = self.budget_snapshot()?;
        Ok(MemoryCompactResult {
            journal_deleted_ops,
            inbox_pruned_ops,
            history_trimmed_entries,
            reclaimed_bytes,
            budget,
        })
    }

    /// Computes live storage budget accounting across files, history, index, sync journal, and inbox.
    pub fn budget_snapshot(&self) -> Result<goat2_contracts::MemoryBudgetSnapshot, MemoryError> {
        let (_, sync_journal_bytes) = self.sync_db.journal_stats()?;
        let (inbox_ops, inbox_bytes) = self.sync_db.inbox_stats()?;
        build_budget_snapshot(
            &self.root,
            BudgetLimits {
                files_target_bytes: self.config.files_target_bytes,
                files_hard_bytes: self.config.files_hard_bytes,
                sync_journal_target_bytes: self.config.sync_limits.journal_target_bytes,
                sync_journal_hard_bytes: self.config.sync_limits.journal_hard_bytes,
            },
            sync_journal_bytes,
            inbox_ops,
            inbox_bytes,
        )
    }

    /// Returns a full `MemoryStatusSnapshot` suitable for UI status subscriptions and tools.
    pub fn status_snapshot(
        &self,
        enabled: bool,
        sync_enabled: bool,
    ) -> Result<MemoryStatusSnapshot, MemoryError> {
        let files = self.list_files(None, false)?;
        let conflicts = self.collect_conflicts_by_slug()?;
        let conflict_count: u32 = conflicts.values().map(|v| v.len() as u32).sum();
        let tombstone_count = read_tombstones(&self.root)?.len() as u32;
        let (index_state, index_error) = self.index.state_readonly();
        let budget = self.budget_snapshot()?;
        let sync = self.sync_db.status_snapshot(sync_enabled)?;

        let semantic = MemorySemanticStatus {
            indexed_chunks: self.vector_index.chunk_count(),
            last_built_at: self
                .vector_index
                .meta()
                .and_then(|m| m.last_built_at.clone()),
            model_id: self
                .vector_index
                .model_id()
                .map_or_else(|| MemorySemanticStatus::default().model_id, str::to_owned),
            ..Default::default()
        };

        Ok(MemoryStatusSnapshot {
            enabled,
            sync_enabled,
            device_id: self.device_id.clone(),
            file_count: files.len() as u32,
            conflict_count,
            tombstone_count,
            index_state,
            index_error,
            budget,
            sync,
            updated_at: now_rfc3339(),
            memory_root_path: self.root.display().to_string(),
            semantic,
            episodic_retention: MemoryEpisodicRetention::default(),
            dream_enabled: false,
            dream_require_l1_approval: false,
            dream_leader_device: None,
            dream_pending_sessions: 0,
            dream_last_run_at: None,
            dream_stage: None,
            pending_l1_approval: None,
            tombstone_purge_progress: Vec::new(),
            has_git_dir: has_git_dir(&self.root),
        })
    }

    // -------------------------------------------------------------------------
    // Internal helpers
    // -------------------------------------------------------------------------

    fn file_cap_for(&self, info: &MemoryPathInfo) -> usize {
        match info.kind {
            MemoryFileKind::L1 | MemoryFileKind::Bot => self.config.l1_file_max_bytes,
            MemoryFileKind::Episodic => self.config.episodic_shard_max_bytes,
            MemoryFileKind::Tombstone => usize::MAX,
            _ => self.config.page_max_bytes,
        }
    }

    fn build_regular_entry(
        &self,
        logical_path: &str,
        conflicts_by_slug: &BTreeMap<String, Vec<String>>,
    ) -> Result<Option<MemoryFileEntry>, MemoryError> {
        let (info, abs) = resolve_logical_path(&self.root, logical_path)?;
        let Some(content) = safe_read_to_string(&self.root, Path::new(&info.path))? else {
            return Ok(None);
        };
        let fm = parse_frontmatter(&content);
        let slug = path_to_slug(&info.path);
        let has_conflict = conflicts_by_slug.get(&slug).is_some_and(|v| !v.is_empty());
        let labels = labels::derive_file_labels(&info.path, &content);

        Ok(Some(MemoryFileEntry {
            path: info.path,
            kind: info.kind,
            bytes: content.len() as u64,
            revision: revision_for(content.as_bytes()),
            updated_at: file_mtime_rfc3339(&abs),
            synced: info.synced,
            virtual_merged: false,
            has_conflict,
            provenance: fm.provenance().map(str::to_owned),
            title: labels.title,
            subtitle: labels.subtitle,
            summary: labels.summary,
        }))
    }

    fn collect_conflicts_by_slug(&self) -> Result<BTreeMap<String, Vec<String>>, MemoryError> {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let conflicts_dir = resolve_no_symlinks(&self.root, Path::new("conflicts"))?;
        if !conflicts_dir.exists() {
            return Ok(map);
        }
        for slug_entry in fs::read_dir(&conflicts_dir)? {
            let slug_entry = slug_entry?;
            if !slug_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(slug) = slug_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if slug.starts_with('.') {
                continue;
            }
            let mut list = Vec::new();
            for file_entry in fs::read_dir(slug_entry.path())? {
                let file_entry = file_entry?;
                let Some(fname) = file_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if fname.ends_with(".md") && !fname.starts_with('.') {
                    list.push(format!("conflicts/{slug}/{fname}"));
                }
            }
            list.sort();
            if !list.is_empty() {
                map.insert(slug, list);
            }
        }
        Ok(map)
    }

    fn collect_synced_disk_paths(&self) -> Result<Vec<String>, MemoryError> {
        let mut out = Vec::new();
        for &l1 in L1_FILES {
            if resolve_no_symlinks(&self.root, Path::new(l1))?.exists() {
                out.push(l1.to_owned());
            }
        }
        for dir_name in [
            "projects",
            "machines",
            "companies",
            "concepts",
            "agent",
            "people",
            "sites",
        ] {
            let dir = resolve_no_symlinks(&self.root, Path::new(dir_name))?;
            if !dir.exists() {
                continue;
            }
            for item in fs::read_dir(&dir)? {
                let item = item?;
                let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !name.ends_with(".md") || name.starts_with('.') {
                    continue;
                }
                let rel = format!("{dir_name}/{name}");
                if let Ok(info) = classify_path(&rel)
                    && info.synced
                {
                    out.push(rel);
                }
            }
            for rel in parts::list_member_pages(&self.root, dir_name)? {
                if classify_path(&rel).is_ok_and(|info| info.synced) {
                    out.push(rel);
                }
            }
        }
        // Bot memory & routines & bot episodic shards
        let bots_dir = resolve_no_symlinks(&self.root, Path::new("bots"))?;
        if bots_dir.exists() {
            for bot_item in fs::read_dir(&bots_dir)? {
                let bot_item = bot_item?;
                if !bot_item.file_type()?.is_dir() {
                    continue;
                }
                let Some(bot_id) = bot_item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if bot_id.starts_with('.') {
                    continue;
                }
                let mem_rel = format!("bots/{bot_id}/MEMORY.md");
                if resolve_no_symlinks(&self.root, Path::new(&mem_rel))?.exists() {
                    out.push(mem_rel);
                }
                let routines_dir = resolve_no_symlinks(
                    &self.root,
                    &Path::new("bots").join(&bot_id).join("routines"),
                )?;
                if routines_dir.exists() {
                    for r_item in fs::read_dir(&routines_dir)? {
                        let r_item = r_item?;
                        if let Some(name) = r_item.file_name().to_str()
                            && name.ends_with(".md")
                            && !name.starts_with('.')
                        {
                            out.push(format!("bots/{bot_id}/routines/{name}"));
                        }
                    }
                }
                let bot_ep_dir = resolve_no_symlinks(
                    &self.root,
                    &Path::new("bots").join(&bot_id).join("episodic"),
                )?;
                if bot_ep_dir.exists() {
                    for date_item in fs::read_dir(&bot_ep_dir)? {
                        let date_item = date_item?;
                        if !date_item.file_type()?.is_dir() {
                            continue;
                        }
                        let Some(date) = date_item.file_name().to_str().map(str::to_owned) else {
                            continue;
                        };
                        if date.starts_with('.') {
                            continue;
                        }
                        for shard_item in fs::read_dir(date_item.path())? {
                            let shard_item = shard_item?;
                            if let Some(name) = shard_item.file_name().to_str()
                                && (name.ends_with(".md") || name.ends_with(".jsonl"))
                                && !name.starts_with('.')
                            {
                                out.push(format!("bots/{bot_id}/episodic/{date}/{name}"));
                            }
                        }
                    }
                }
            }
        }
        // Episodic shards (both `.md` and legacy `.jsonl`)
        for date in list_dates(&self.root)? {
            let date_dir = resolve_no_symlinks(&self.root, &Path::new("episodic").join(&date))?;
            if !date_dir.exists() {
                continue;
            }
            for item in fs::read_dir(&date_dir)? {
                let item = item?;
                let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if (name.ends_with(".md") || name.ends_with(".jsonl")) && !name.starts_with('.') {
                    out.push(format!("episodic/{date}/{name}"));
                }
            }
        }
        // Conflicts
        for paths in self.collect_conflicts_by_slug()?.into_values() {
            out.extend(paths);
        }
        out.sort();
        Ok(out)
    }

    fn load_searchable_docs(&self) -> Result<Vec<SearchableDoc>, MemoryError> {
        let entries = self.list_files(None, false)?;
        let mut docs = Vec::with_capacity(entries.len());
        for entry in entries {
            if let Ok(doc) = self.read_file(&entry.path, false) {
                docs.push(SearchableDoc {
                    path: doc.path,
                    kind: doc.kind,
                    revision: doc.revision,
                    updated_at: doc.updated_at,
                    content: doc.content,
                });
            }
        }
        Ok(docs)
    }

    fn reindex_regular_file(&mut self, logical_path: &str) -> Result<(), MemoryError> {
        let Ok((info, abs)) = resolve_logical_path(&self.root, logical_path) else {
            return Ok(());
        };
        if let Some(content) = safe_read_to_string(&self.root, Path::new(&info.path))? {
            self.index.upsert_doc(&IndexDoc {
                path: info.path,
                kind: kind_to_str(info.kind).to_owned(),
                revision: revision_for(content.as_bytes()),
                updated_at: file_mtime_rfc3339(&abs),
                bytes: content.len() as u64,
                content,
            })?;
        } else {
            self.index.remove_doc(&info.path)?;
        }
        Ok(())
    }

    fn reindex_episodic_shard_path(&mut self, logical_path: &str) -> Result<(), MemoryError> {
        if is_shared_episodic_path(logical_path) {
            if let Some(date) = episodic_date_from_path(logical_path).map(str::to_owned) {
                self.reindex_episodic_date(&date)?;
                if self.vector_index.is_available()
                    && let Ok(vpath) = episodic::virtual_logical_path(&date)
                {
                    let _ = self.vector_index.remove_path(&vpath);
                }
            }
        } else {
            self.reindex_regular_file(logical_path)?;
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(logical_path);
            }
        }
        Ok(())
    }

    fn reindex_episodic_date(&mut self, date: &str) -> Result<(), MemoryError> {
        let vpath = episodic::virtual_logical_path(date)?;
        if let Some(merged) = render_merged_date(&self.root, date)? {
            self.index.upsert_doc(&IndexDoc {
                path: merged.path,
                kind: kind_to_str(MemoryFileKind::Episodic).to_owned(),
                revision: merged.revision,
                updated_at: merged.updated_at,
                bytes: merged.bytes,
                content: merged.content,
            })?;
        } else {
            self.index.remove_doc(&vpath)?;
        }
        Ok(())
    }
}

fn has_any_memory_files(root: &Path) -> Result<bool, MemoryError> {
    if !root.exists() {
        return Ok(false);
    }
    for &l1 in L1_FILES {
        if root.join(l1).exists() {
            return Ok(true);
        }
    }
    for dir_name in [
        "projects",
        "machines",
        "companies",
        "concepts",
        "agent",
        "people",
        "sites",
        "bots",
        "threads",
        "episodic",
    ] {
        let dir = root.join(dir_name);
        if dir.is_dir() && fs::read_dir(&dir)?.next().is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn upsert_memory_block(existing: &str, memory_id: &str, new_block: &str) -> (String, bool) {
    let lines: Vec<&str> = existing.lines().collect();

    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.starts_with("<!--")
            && trimmed.ends_with("-->")
            && crate::forget::contains_memory_marker(trimmed, memory_id)
        {
            let mut end = i + 1;
            while end < lines.len() {
                let t = lines[end].trim();
                if t.is_empty() || t.starts_with("<!-- mem:") || t.starts_with('#') {
                    break;
                }
                end += 1;
            }
            let mut rebuilt: Vec<String> = Vec::with_capacity(lines.len());
            for line in &lines[..i] {
                rebuilt.push((*line).to_owned());
            }
            rebuilt.push(new_block.to_owned());
            for line in &lines[end..] {
                rebuilt.push((*line).to_owned());
            }
            let mut out = rebuilt.join("\n");
            if !out.ends_with('\n') {
                out.push('\n');
            }
            return (out, true);
        }
        i += 1;
    }

    let mut out = existing.trim_end().to_owned();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(new_block);
    out.push('\n');
    (out, false)
}

fn filter_episodic_lines_against_tombstones(
    body: &str,
    shard_path: &str,
    tombstones: &[ForgetTombstone],
) -> String {
    let parsed = parse_shard_records(body, shard_path);
    let mut kept_records = Vec::new();
    for rec in parsed {
        if scan_for_secrets(&rec.text).is_err() {
            continue;
        }
        let blocked = check_anti_resurrection(
            tombstones,
            rec.path.as_deref().or(Some(shard_path)),
            Some(&rec.id),
            rec.source_id.as_deref(),
            &rec.text,
        )
        .is_some();
        if !blocked {
            kept_records.push(rec);
        }
    }
    if kept_records.is_empty() {
        return String::new();
    }
    if shard_path.ends_with(".md") {
        let date = episodic_date_from_path(shard_path).unwrap_or("1970-01-01");
        let device = shard_path
            .rsplit('/')
            .next()
            .unwrap_or("unknown")
            .trim_end_matches(".md");
        render_markdown_shard(date, device, &kept_records)
    } else {
        let mut out = String::new();
        for rec in &kept_records {
            if let Ok(line) = serde_json::to_string(rec) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }
}

fn extract_source_ids(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(pos) = rest.find("src:") {
        let after = &rest[pos + 4..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, ']' | ')' | '>' | ',' | ';'))
            .unwrap_or(after.len());
        let token = &after[..end];
        if !token.is_empty() {
            out.push(token.to_owned());
        }
        rest = &after[end..];
    }
    out
}

fn split_source_id(source_id: &str) -> (Option<String>, Option<String>) {
    if let Some((t, m)) = source_id.split_once(':') {
        let tid = (!t.is_empty()).then(|| t.to_owned());
        let mid = (!m.is_empty()).then(|| m.to_owned());
        (tid, mid)
    } else {
        (None, None)
    }
}

fn kind_to_str(kind: MemoryFileKind) -> &'static str {
    match kind {
        MemoryFileKind::L1 => "l1",
        MemoryFileKind::Project => "project",
        MemoryFileKind::Machine => "machine",
        MemoryFileKind::Company => "company",
        MemoryFileKind::Concept => "concept",
        MemoryFileKind::Agent => "agent",
        MemoryFileKind::People => "people",
        MemoryFileKind::Site => "site",
        MemoryFileKind::Bot => "bot",
        MemoryFileKind::Routine => "routine",
        MemoryFileKind::Thread => "thread",
        MemoryFileKind::Episodic => "episodic",
        MemoryFileKind::Conflict => "conflict",
        MemoryFileKind::Tombstone => "tombstone",
    }
}

fn sanitize_comment_token(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace() && !matches!(c, '<' | '>'))
        .collect::<String>()
        .replace("--", "-")
}

fn scope_to_str(scope: MemoryScope) -> &'static str {
    match scope {
        MemoryScope::User => "user",
        MemoryScope::Project => "project",
        MemoryScope::Thread => "thread",
    }
}

/// Tracks the net set of relative disk paths written vs removed within one sync batch or snapshot chunk.
#[derive(Debug, Default)]
struct DiskMutationTracker {
    written: BTreeSet<String>,
    removed: BTreeSet<String>,
}

impl DiskMutationTracker {
    fn record_write(&mut self, path: String) {
        self.removed.remove(&path);
        self.written.insert(path);
    }

    fn record_remove(&mut self, path: String) {
        self.written.remove(&path);
        self.removed.insert(path);
    }

    fn into_sorted_vecs(self) -> (Vec<String>, Vec<String>) {
        (
            self.written.into_iter().collect(),
            self.removed.into_iter().collect(),
        )
    }
}

fn parse_iso_naive_date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()
}

/// Collects all expired episodic shards strictly older than `cutoff` under both shared
/// `episodic/YYYY-MM-DD/` and bot-scoped `bots/<botId>/episodic/YYYY-MM-DD/`.
///
/// Returns `(rel_path, date_str, filename, is_bot_shard)` sorted deterministically by `rel_path`.
fn collect_expired_episodic_shards(
    root: &Path,
    cutoff: NaiveDate,
) -> Result<Vec<(String, String, String, bool)>, MemoryError> {
    let mut out = Vec::new();
    let shared_dir = resolve_no_symlinks(root, Path::new("episodic"))?;
    if shared_dir.exists() {
        collect_expired_shards_under(&shared_dir, "episodic", cutoff, false, &mut out)?;
    }

    let bots_dir = resolve_no_symlinks(root, Path::new("bots"))?;
    if bots_dir.exists() {
        for bot_entry in fs::read_dir(&bots_dir)? {
            let bot_entry = bot_entry?;
            let ft = bot_entry.file_type()?;
            if ft.is_symlink() || !ft.is_dir() {
                continue;
            }
            let Some(bot_id) = bot_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if bot_id.starts_with('.') {
                continue;
            }
            let bot_ep_rel = Path::new("bots").join(&bot_id).join("episodic");
            let bot_ep_dir = resolve_no_symlinks(root, &bot_ep_rel)?;
            if bot_ep_dir.exists() {
                collect_expired_shards_under(
                    &bot_ep_dir,
                    &format!("bots/{bot_id}/episodic"),
                    cutoff,
                    true,
                    &mut out,
                )?;
            }
        }
    }

    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn collect_expired_shards_under(
    episodic_dir: &Path,
    prefix: &str,
    cutoff: NaiveDate,
    is_bot_shard: bool,
    out: &mut Vec<(String, String, String, bool)>,
) -> Result<(), MemoryError> {
    for entry in fs::read_dir(episodic_dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let Some(date_str) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(date) = parse_iso_naive_date(&date_str) else {
            continue;
        };
        if date >= cutoff {
            continue;
        }
        for shard_entry in fs::read_dir(entry.path())? {
            let shard_entry = shard_entry?;
            let sft = shard_entry.file_type()?;
            if sft.is_symlink() || !sft.is_file() {
                continue;
            }
            let Some(fname) = shard_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !fname.starts_with('.') && (fname.ends_with(".md") || fname.ends_with(".jsonl")) {
                let rel_path = format!("{prefix}/{date_str}/{fname}");
                out.push((rel_path, date_str.clone(), fname, is_bot_shard));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod watcher_sync_tests {
    use super::*;
    use chrono::TimeZone;
    use tempfile::TempDir;

    fn make_edit(path: &str, content: &str) -> EditRequest {
        EditRequest {
            path: path.to_owned(),
            content: content.to_owned(),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: "test".to_owned(),
            source: None,
        }
    }

    #[test]
    fn create_only_write_refuses_concurrent_create_before_publish() {
        let dir = TempDir::new().unwrap();
        let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
        let mut req = make_edit("projects/undo.md", "restored\n");
        req.base_revision = Some(String::new());
        crate::io::before_publish(|path| fs::write(path, "concurrent\n").unwrap());

        let err = store.write_file(req).unwrap_err();
        match err {
            MemoryError::Conflict {
                current_revision,
                current_content,
            } => {
                assert_eq!(current_revision, revision_for(b"concurrent\n"));
                assert_eq!(current_content, "concurrent\n");
            }
            other => panic!("expected conflict, got {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(dir.path().join("projects/undo.md")).unwrap(),
            "concurrent\n"
        );
        assert!(
            fs::read_dir(dir.path().join("projects"))
                .unwrap()
                .all(|entry| !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".tmp."))
        );
    }

    #[test]
    fn create_only_write_succeeds_when_absent() {
        let dir = TempDir::new().unwrap();
        let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
        let mut req = make_edit("projects/undo.md", "restored\n");
        req.base_revision = Some(String::new());
        assert!(store.write_file(req).unwrap().created);
        assert_eq!(
            fs::read_to_string(dir.path().join("projects/undo.md")).unwrap(),
            "restored\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn create_only_write_refuses_concurrent_symlink() {
        let dir = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let target = outside.path().join("target.md");
        fs::write(&target, "outside\n").unwrap();
        let mut store = MemoryStore::open(dir.path(), "dev-a").unwrap();
        let mut req = make_edit("projects/undo.md", "restored\n");
        req.base_revision = Some(String::new());
        let link_target = target.clone();
        crate::io::before_publish(move |path| {
            std::os::unix::fs::symlink(link_target, path).unwrap()
        });
        assert!(matches!(
            store.write_file(req),
            Err(MemoryError::SymlinkRefused { .. })
        ));
        assert_eq!(fs::read_to_string(target).unwrap(), "outside\n");
        assert!(
            fs::symlink_metadata(dir.path().join("projects/undo.md"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn apply_remote_ops_and_snapshot_track_exact_written_and_removed_disk_paths() {
        let dir_a = TempDir::new().unwrap();
        let dir_b = TempDir::new().unwrap();
        let dir_c = TempDir::new().unwrap();
        let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
        let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();
        let mut c = MemoryStore::open(dir_c.path(), "dev-c").unwrap();

        // A writes two pages, appends an episodic shard, and deletes one page.
        a.write_file(make_edit("projects/alpha.md", "# Alpha\n- Keep me.\n"))
            .unwrap();
        a.write_file(make_edit("projects/temp.md", "# Temp\n- Remove me.\n"))
            .unwrap();
        let ep_path = a
            .append_episodic_record(
                "2026-12-02",
                EpisodicRecord {
                    id: "ep-track-1".to_owned(),
                    at: "2026-12-02T10:00:00Z".to_owned(),
                    device_id: "dev-a".to_owned(),
                    actor: "user".to_owned(),
                    scope: "shared".to_owned(),
                    path: Some("projects/alpha.md".to_owned()),
                    source_id: None,
                    text: "Tracked remote episodic entry.".to_owned(),
                },
            )
            .unwrap();
        let (ops1, _) = a
            .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
            .unwrap();
        let out1 = b.apply_remote_ops(&ops1, 1000).unwrap();
        assert_eq!(
            out1.written_paths,
            vec![
                ep_path.clone(),
                "projects/alpha.md".to_owned(),
                "projects/temp.md".to_owned()
            ]
        );
        assert!(out1.removed_paths.is_empty());

        // A removes projects/temp.md and forgets a sentence in projects/alpha.md.
        a.remove_file("projects/temp.md", "ui").unwrap();
        let (ops2, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        let out2 = b.apply_remote_ops(&ops2, 2000).unwrap();
        assert!(out2.written_paths.is_empty());
        assert_eq!(out2.removed_paths, vec!["projects/temp.md".to_owned()]);

        // Concurrent edit creates a conflict file tracked in written_paths.
        a.write_file(make_edit("projects/alpha.md", "# Alpha\n- From A.\n"))
            .unwrap();
        b.write_file(make_edit("projects/alpha.md", "# Alpha\n- From B.\n"))
            .unwrap();
        let (ops_conflict, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        let out_conflict = b.apply_remote_ops(&ops_conflict, 3000).unwrap();
        assert_eq!(out_conflict.conflicts_created, 1);
        assert!(
            out_conflict
                .written_paths
                .iter()
                .any(|p| p.starts_with("conflicts/")),
            "expected conflict file in written_paths: {:?}",
            out_conflict.written_paths
        );

        // Snapshot into C reports written paths cleanly.
        let chunks = a.build_snapshot(256 * 1024).unwrap();
        let mut snap_written = BTreeSet::new();
        for (idx, ch) in chunks.iter().enumerate() {
            let snap_out = c
                .apply_snapshot_chunk(
                    &ch.files,
                    &ch.forgotten_lines,
                    &ch.vector,
                    idx + 1 == chunks.len(),
                    4000,
                )
                .unwrap();
            snap_written.extend(snap_out.written_paths);
        }
        assert!(snap_written.contains("projects/alpha.md"));
        assert!(snap_written.contains(&ep_path));
    }

    #[test]
    fn record_external_change_syncs_edits_and_deletes_and_blocks_secrets() {
        let dir_a = TempDir::new().unwrap();
        let dir_b = TempDir::new().unwrap();
        let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
        let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

        // 1. External editor creates projects/obsidian.md on A.
        let v1 = "# Obsidian Note\n- External edit v1.\n";
        fs::create_dir_all(dir_a.path().join("projects")).unwrap();
        fs::write(dir_a.path().join("projects/obsidian.md"), v1).unwrap();
        let run1 = a
            .record_external_change("projects/obsidian.md", Some(v1), "external-editor")
            .unwrap();
        assert!(run1.is_some());

        // Sync A -> B: B receives the externally edited file cleanly.
        let (ops1, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        assert_eq!(ops1.len(), 1);
        assert_eq!(ops1[0].kind, MemoryOpKind::Put);
        let out1 = b.apply_remote_ops(&ops1, 1000).unwrap();
        assert_eq!(out1.written_paths, vec!["projects/obsidian.md".to_owned()]);
        assert_eq!(
            b.read_file("projects/obsidian.md", false).unwrap().content,
            v1
        );

        // 2. Rapid follow-up edit with `record_history = false` STILL emits a Pen 2 sync op!
        let v2 = "# Obsidian Note\n- External edit v2 within coalesce window.\n";
        fs::write(dir_a.path().join("projects/obsidian.md"), v2).unwrap();
        let run2 = a
            .record_external_change_with_history(
                "projects/obsidian.md",
                Some(v2),
                "external-editor",
                false,
            )
            .unwrap();
        assert!(run2.is_none());
        let (ops2, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        assert_eq!(ops2.len(), 1);
        assert_eq!(ops2[0].kind, MemoryOpKind::Put);
        b.apply_remote_ops(&ops2, 2000).unwrap();
        assert_eq!(
            b.read_file("projects/obsidian.md", false).unwrap().content,
            v2
        );

        // 3. External edit containing a secret MUST NOT emit a Pen 2 sync op.
        let secret_body = "Token: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n";
        fs::write(dir_a.path().join("projects/secret.md"), secret_body).unwrap();
        let secret_run = a
            .record_external_change("projects/secret.md", Some(secret_body), "external-editor")
            .unwrap();
        assert!(secret_run.is_none());
        let (secret_ops, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        assert!(
            secret_ops.is_empty(),
            "secrets must never be queued for sync"
        );

        // 4. External deletion of projects/obsidian.md on A emits Delete op and converges on B!
        fs::remove_file(dir_a.path().join("projects/obsidian.md")).unwrap();
        let del_run = a
            .record_external_change("projects/obsidian.md", None, "external-editor")
            .unwrap();
        assert!(del_run.is_some());
        let (ops3, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        assert_eq!(ops3.len(), 1);
        assert_eq!(ops3[0].kind, MemoryOpKind::Delete);
        let out3 = b.apply_remote_ops(&ops3, 3000).unwrap();
        assert_eq!(out3.removed_paths, vec!["projects/obsidian.md".to_owned()]);
        assert_eq!(out3.conflicts_created, 0);
        assert!(b.read_file("projects/obsidian.md", false).is_err());
    }

    #[test]
    fn prune_expired_episodic_syncs_and_converges_without_resurrection_or_conflicts() {
        let dir_a = TempDir::new().unwrap();
        let dir_b = TempDir::new().unwrap();
        let dir_c = TempDir::new().unwrap();
        let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
        let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();
        let mut c = MemoryStore::open(dir_c.path(), "dev-c").unwrap();

        // Seed an old shared episodic shard, an old bot episodic shard, and a fresh shard on A.
        let old_shared = a
            .append_episodic_record(
                "2026-10-01",
                EpisodicRecord {
                    id: "ep-old-shared".to_owned(),
                    at: "2026-10-01T10:00:00Z".to_owned(),
                    device_id: "dev-a".to_owned(),
                    actor: "user".to_owned(),
                    scope: "shared".to_owned(),
                    path: Some("projects/alpha.md".to_owned()),
                    source_id: None,
                    text: "Expired shared secret note xylophone.".to_owned(),
                },
            )
            .unwrap();
        let fresh_shared = a
            .append_episodic_record(
                "2026-12-01",
                EpisodicRecord {
                    id: "ep-fresh-shared".to_owned(),
                    at: "2026-12-01T10:00:00Z".to_owned(),
                    device_id: "dev-a".to_owned(),
                    actor: "user".to_owned(),
                    scope: "shared".to_owned(),
                    path: Some("projects/alpha.md".to_owned()),
                    source_id: None,
                    text: "Fresh recent note stays intact.".to_owned(),
                },
            )
            .unwrap();

        let bot_old_path = "bots/ops-bot/episodic/2026-10-01/dev-a.md";
        let bot_old_md = "# Episodic Log — 2026-10-01 (device: dev-a)\n\n## 09:00 UTC · scope:bot:ops-bot\n<!-- e:01JE9BOTOLD000000000000001 at:2026-10-01T09:00:00Z device:dev-a actor:user observed:2026-10-01 scope:bot:ops-bot -->\n- Expired bot canary note quicksilver.\n";
        atomic_write(dir_a.path(), Path::new(bot_old_path), bot_old_md.as_bytes()).unwrap();
        a.record_local_episodic_append(bot_old_path, bot_old_md)
            .unwrap();

        // Sync initial shards A -> B.
        let (init_ops, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        b.apply_remote_ops(&init_ops, 1000).unwrap();
        assert!(
            b.read_file("episodic/2026-10-01.md", false)
                .unwrap()
                .content
                .contains("xylophone")
        );
        assert!(
            b.read_file(bot_old_path, false)
                .unwrap()
                .content
                .contains("quicksilver")
        );

        // Capture a stale pre-prune AppendEpisodic op to test anti-resurrection later.
        let stale_append = MemorySyncOp {
            op_id: "dev-offline:1".to_owned(),
            origin: "dev-offline".to_owned(),
            seq: 1,
            hlc: MemoryHlc { ms: 100, c: 0 },
            path: old_shared.clone(),
            kind: MemoryOpKind::AppendEpisodic,
            content_sha256: None,
            body: Some(
                serde_json::to_string(&EpisodicRecord {
                    id: "ep-stale-resurrect".to_owned(),
                    at: "2026-10-01T11:00:00Z".to_owned(),
                    device_id: "dev-offline".to_owned(),
                    actor: "user".to_owned(),
                    scope: "shared".to_owned(),
                    path: None,
                    source_id: None,
                    text: "Stale zombie note must not resurrect.".to_owned(),
                })
                .unwrap(),
            ),
            forget_target: None,
            base_hlc: None,
            base_origin: None,
        };

        // Prune expired shards (> 30d) on A.
        let now = Utc.with_ymd_and_hms(2026, 12, 2, 12, 0, 0).unwrap();
        let prune_res = a
            .prune_expired_episodic(MemoryEpisodicRetention::Days30, now)
            .unwrap();
        assert_eq!(prune_res.pruned_shards, 2);
        assert_eq!(
            prune_res.modified_paths,
            vec![bot_old_path.to_owned(), old_shared.clone()]
        );
        assert_eq!(prune_res.tombstone_ids.len(), 2);

        // Sync prune ops A -> B.
        let (prune_ops, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        assert!(
            prune_ops.iter().any(|op| op.kind == MemoryOpKind::Forget),
            "prune must emit Forget ops"
        );
        assert!(
            prune_ops.iter().any(|op| op.kind == MemoryOpKind::Put),
            "prune must emit stub Put ops"
        );
        let apply_out = b.apply_remote_ops(&prune_ops, 5000).unwrap();
        assert_eq!(apply_out.conflicts_created, 0);
        assert_eq!(
            apply_out.written_paths,
            vec![bot_old_path.to_owned(), old_shared.clone()]
        );

        // Both A and B have identical provenance stubs and zero expired plaintext!
        for (label, store) in [("A", &a), ("B", &b)] {
            let shared_raw = fs::read_to_string(store.root().join(&old_shared)).unwrap();
            assert!(is_pruned_stub(&shared_raw), "{label} shared stub missing");
            assert!(
                !shared_raw.contains("xylophone"),
                "{label} leaked expired shared text"
            );

            let bot_raw = fs::read_to_string(store.root().join(bot_old_path)).unwrap();
            assert!(is_pruned_stub(&bot_raw), "{label} bot stub missing");
            assert!(
                !bot_raw.contains("quicksilver"),
                "{label} leaked expired bot text"
            );

            let fresh_raw = fs::read_to_string(store.root().join(&fresh_shared)).unwrap();
            assert!(
                fresh_raw.contains("Fresh recent note stays intact."),
                "{label}"
            );
        }

        // Stale AppendEpisodic arriving on B after pruning MUST NOT resurrect raw entries!
        b.apply_remote_ops(&[stale_append], 6000).unwrap();
        let b_shared_after = fs::read_to_string(b.root().join(&old_shared)).unwrap();
        assert!(is_pruned_stub(&b_shared_after));
        assert!(!b_shared_after.contains("zombie"));

        // Snapshot from A to brand-new Peer C also delivers the pruned stubs cleanly!
        let chunks = a.build_snapshot(256 * 1024).unwrap();
        for (idx, ch) in chunks.iter().enumerate() {
            let snap_out = c
                .apply_snapshot_chunk(
                    &ch.files,
                    &ch.forgotten_lines,
                    &ch.vector,
                    idx + 1 == chunks.len(),
                    7000,
                )
                .unwrap();
            assert_eq!(snap_out.conflicts_created, 0);
        }
        let c_shared = fs::read_to_string(c.root().join(&old_shared)).unwrap();
        assert!(is_pruned_stub(&c_shared));
        assert!(!c_shared.contains("xylophone"));
        let c_bot = fs::read_to_string(c.root().join(bot_old_path)).unwrap();
        assert!(is_pruned_stub(&c_bot));
        assert!(!c_bot.contains("quicksilver"));
    }

    #[test]
    fn remote_sync_bot_episodic_shard_indexes_in_bot_scope_only_and_not_shared_scope() {
        let dir_a = TempDir::new().unwrap();
        let dir_b = TempDir::new().unwrap();
        let mut a = MemoryStore::open(dir_a.path(), "dev-a").unwrap();
        let mut b = MemoryStore::open(dir_b.path(), "dev-b").unwrap();

        let bot_shard = episodic::bot_shard_logical_path("ops-bot", "2026-12-02", "dev-a").unwrap();
        assert_eq!(bot_shard, "bots/ops-bot/episodic/2026-12-02/dev-a.md");

        let entry_md = "\
# Episodic Log — 2026-12-02 (device: dev-a)

## 14:30 UTC · scope:bot:ops-bot
<!-- e:01JE9BOTSYNC00000000000001 at:2026-12-02T14:30:00Z device:dev-a actor:user observed:2026-12-02 scope:bot:ops-bot -->
- Verify cobalt_nebula canary metrics before promoting Seoul cluster.
";
        atomic_write(dir_a.path(), Path::new(&bot_shard), entry_md.as_bytes()).unwrap();
        a.record_local_episodic_append(&bot_shard, entry_md)
            .unwrap();

        // Sync A -> B.
        let (ops, _) = a
            .ops_since(&b.version_vector().unwrap(), 100, 1024 * 1024)
            .unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].kind, MemoryOpKind::AppendEpisodic);
        assert_eq!(ops[0].path, bot_shard);

        let out = b.apply_remote_ops(&ops, 2000).unwrap();
        assert_eq!(out.written_paths, vec![bot_shard.clone()]);

        // Verify shared episodic directory was NOT created or polluted on B!
        assert!(!b.root().join("episodic").exists());
        assert!(b.read_file("episodic/2026-12-02.md", false).is_err());

        // Verify FTS5 indexed the exact bot shard path on B immediately (without needing rebuild_index).
        let fts_hits = b.index.query_fts("\"cobalt_nebula\"", 10).unwrap();
        assert_eq!(fts_hits.len(), 1);
        assert_eq!(fts_hits[0].path, bot_shard);

        // Search in `ops-bot` scope finds the synced bot episodic shard!
        let bot_hits = b
            .search_v2(
                HybridSearchV2Request {
                    query: "cobalt_nebula canary".to_owned(),
                    bot_id: Some("ops-bot".to_owned()),
                    exclude_shared_memory: true,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(bot_hits.hits.len(), 1);
        assert_eq!(bot_hits.hits[0].path, bot_shard);

        // Search in shared scope (`bot_id: None, include_bots: false`) MUST NOT see it!
        let shared_hits = b
            .search_v2(
                HybridSearchV2Request {
                    query: "cobalt_nebula canary".to_owned(),
                    bot_id: None,
                    include_bots: false,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert!(
            shared_hits.hits.is_empty(),
            "bot episodic shard must never leak into shared scope: {:?}",
            shared_hits.hits
        );

        // Search in a different bot's scope MUST NOT see it!
        let other_bot_hits = b
            .search_v2(
                HybridSearchV2Request {
                    query: "cobalt_nebula canary".to_owned(),
                    bot_id: Some("finance-bot".to_owned()),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert!(other_bot_hits.hits.is_empty());

        // Rebuild index preserves the bot episodic shard in FTS5!
        b.rebuild_index().unwrap();
        let fts_after_rebuild = b.index.query_fts("\"cobalt_nebula\"", 10).unwrap();
        assert_eq!(fts_after_rebuild.len(), 1);
        assert_eq!(fts_after_rebuild[0].path, bot_shard);
    }

    #[test]
    fn remote_ops_and_snapshot_reject_secrets_and_caps_without_wedging_healthy_sync() {
        let dir = TempDir::new().unwrap();
        let cfg = MemoryStoreConfig {
            l1_file_max_bytes: 256,
            page_max_bytes: 512,
            episodic_shard_max_bytes: 512,
            files_target_bytes: 512,
            files_hard_bytes: 768,
            ..Default::default()
        };
        let mut store = MemoryStore::open_with_config(dir.path(), "dev-local", cfg).unwrap();

        let fake_secret = concat!("gh", "p_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
        let make_op =
            |seq: u64, hlc_ms: u64, kind: MemoryOpKind, path: &str, body: Option<String>| {
                MemorySyncOp {
                    op_id: format!("op-remote-{seq}"),
                    origin: "dev-remote".to_owned(),
                    seq,
                    hlc: MemoryHlc { ms: hlc_ms, c: 0 },
                    path: path.to_owned(),
                    kind,
                    content_sha256: body.as_deref().map(|b| sha256_hex(b.as_bytes())),
                    body,
                    forget_target: None,
                    base_hlc: None,
                    base_origin: None,
                }
            };

        // 1. Remote Put containing a secret MUST be rejected without writing to disk,
        //    indexing into FTS5, storing for relay, or wedging subsequent healthy ops!
        let op1_secret_put = make_op(
            1,
            1000,
            MemoryOpKind::Put,
            "MEMORY.md",
            Some(format!("# Leaked\n- secret_canary_put {fake_secret}\n")),
        );
        // 2. Remote AppendEpisodic containing a secret MUST be rejected cleanly.
        let op2_secret_ep = make_op(
            2,
            1010,
            MemoryOpKind::AppendEpisodic,
            "episodic/2026-12-06/dev-remote.md",
            Some(format!(
                "- [2026-12-06T10:00:00Z] (dev-remote/ep-sec-1) secret_canary_ep {fake_secret}\n"
            )),
        );
        // 3. Remote Put exceeding per-file l1_file_max_bytes (256) MUST be rejected cleanly.
        let op3_oversize_l1 = make_op(3, 1020, MemoryOpKind::Put, "USER.md", Some("x".repeat(400)));
        // 4. Subsequent healthy Put from the SAME origin MUST still apply cleanly (no wedge).
        let op4_healthy = make_op(
            4,
            1030,
            MemoryOpKind::Put,
            "projects/healthy.md",
            Some("# Healthy\n- healthy_canary_sync\n".to_owned()),
        );
        // 5. Remote Put exceeding store files_hard_bytes (768) via two large pages:
        //    first fits (450B), second pushes total > 768B and MUST be rejected cleanly.
        let op5_fits_budget = make_op(
            5,
            1040,
            MemoryOpKind::Put,
            "projects/p1.md",
            Some("a".repeat(450)),
        );
        let op6_over_budget = make_op(
            6,
            1050,
            MemoryOpKind::Put,
            "projects/p2.md",
            Some("b".repeat(450)),
        );
        // 6. Healthy tiny Put after budget rejection MUST still advance sync cleanly.
        let op7_tiny_ok = make_op(
            7,
            1060,
            MemoryOpKind::Put,
            "projects/tiny.md",
            Some("ok\n".to_owned()),
        );

        let batch = vec![
            op1_secret_put,
            op2_secret_ep,
            op3_oversize_l1,
            op4_healthy,
            op5_fits_budget,
            op6_over_budget,
            op7_tiny_ok,
        ];
        let out = store.apply_remote_ops(&batch, 2000).unwrap();

        assert!(
            !dir.path().join("MEMORY.md").exists(),
            "secret remote Put must never be written to disk"
        );
        assert!(
            !dir.path()
                .join("episodic/2026-12-06/dev-remote.md")
                .exists(),
            "secret remote AppendEpisodic must never be written to disk"
        );
        assert!(
            !dir.path().join("USER.md").exists(),
            "oversize remote Put must never be written to disk"
        );
        assert!(
            !dir.path().join("projects/p2.md").exists(),
            "over-budget remote Put must never be written to disk"
        );
        assert_eq!(
            store
                .read_file("projects/healthy.md", false)
                .unwrap()
                .content,
            "# Healthy\n- healthy_canary_sync\n"
        );
        assert_eq!(
            store.read_file("projects/tiny.md", false).unwrap().content,
            "ok\n"
        );
        assert!(
            store
                .index
                .query_fts("\"secret_canary_put\"", 10)
                .unwrap()
                .is_empty(),
            "secret remote Put must never enter FTS5"
        );
        assert!(
            store
                .index
                .query_fts("\"secret_canary_ep\"", 10)
                .unwrap()
                .is_empty(),
            "secret remote AppendEpisodic must never enter FTS5"
        );
        assert_eq!(
            store.version_vector().unwrap().get("dev-remote"),
            7,
            "version vector must still advance past rejected ops so sync never wedges"
        );
        assert!(
            out.dropped_ops >= 4,
            "rejected ops should be counted in dropped_ops: {out:?}"
        );
        // Rejected secret ops must NOT be stored for third-party relay.
        let (relayed, _) = store
            .ops_since(&MemoryVersionVector::default(), 100, 1024 * 1024)
            .unwrap();
        assert!(
            relayed
                .iter()
                .all(|op| !op.body.as_deref().unwrap_or("").contains(fake_secret)),
            "secret op must never be retained in sync_ops for relay"
        );

        // 7. Snapshot chunk with secret L1, secret conflict, secret episodic, oversize L1,
        //    over-budget page, and a healthy page: only the healthy page writes cleanly!
        let snap_dir = TempDir::new().unwrap();
        let snap_cfg = MemoryStoreConfig {
            l1_file_max_bytes: 256,
            page_max_bytes: 512,
            episodic_shard_max_bytes: 512,
            files_target_bytes: 512,
            files_hard_bytes: 600,
            ..Default::default()
        };
        let mut snap_store =
            MemoryStore::open_with_config(snap_dir.path(), "dev-snap", snap_cfg).unwrap();
        let snap_files = vec![
            MemorySnapshotFile {
                path: "MEMORY.md".to_owned(),
                hlc: MemoryHlc { ms: 3000, c: 0 },
                origin: "dev-remote".to_owned(),
                revision: "r1".to_owned(),
                content: format!("# Secret Snap\n- snap_secret_l1 {fake_secret}\n"),
            },
            MemorySnapshotFile {
                path: "conflicts/memory/3000-0-dev-remote.md".to_owned(),
                hlc: MemoryHlc { ms: 3001, c: 0 },
                origin: "dev-remote".to_owned(),
                revision: "r2".to_owned(),
                content: format!("# Secret Conflict\n- snap_secret_conflict {fake_secret}\n"),
            },
            MemorySnapshotFile {
                path: "episodic/2026-12-06/dev-remote.md".to_owned(),
                hlc: MemoryHlc { ms: 3002, c: 0 },
                origin: "dev-remote".to_owned(),
                revision: "r3".to_owned(),
                content: format!(
                    "- [2026-12-06T10:00:00Z] (dev-remote/ep-snap-1) snap_secret_ep {fake_secret}\n"
                ),
            },
            MemorySnapshotFile {
                path: "USER.md".to_owned(),
                hlc: MemoryHlc { ms: 3003, c: 0 },
                origin: "dev-remote".to_owned(),
                revision: "r4".to_owned(),
                content: "u".repeat(400),
            },
            MemorySnapshotFile {
                path: "projects/snap_ok.md".to_owned(),
                hlc: MemoryHlc { ms: 3004, c: 0 },
                origin: "dev-remote".to_owned(),
                revision: "r5".to_owned(),
                content: "k".repeat(450),
            },
            MemorySnapshotFile {
                path: "projects/snap_over_budget.md".to_owned(),
                hlc: MemoryHlc { ms: 3005, c: 0 },
                origin: "dev-remote".to_owned(),
                revision: "r6".to_owned(),
                content: "m".repeat(450),
            },
        ];
        let snap_out = snap_store
            .apply_snapshot_chunk(
                &snap_files,
                &[],
                &MemoryVersionVector::default(),
                true,
                3100,
            )
            .unwrap();
        assert!(!snap_dir.path().join("MEMORY.md").exists());
        assert!(
            !snap_dir
                .path()
                .join("conflicts/memory/3000-0-dev-remote.md")
                .exists()
        );
        assert!(
            !snap_dir
                .path()
                .join("episodic/2026-12-06/dev-remote.md")
                .exists()
        );
        assert!(!snap_dir.path().join("USER.md").exists());
        assert!(
            !snap_dir
                .path()
                .join("projects/snap_over_budget.md")
                .exists()
        );
        assert_eq!(
            snap_out.written_paths,
            vec!["projects/snap_ok.md".to_owned()]
        );
        assert!(
            snap_store
                .index
                .query_fts("\"snap_secret_l1\"", 10)
                .unwrap()
                .is_empty()
        );

        // 8. Concurrent conflict loser sibling with secret MUST NOT be written as a conflict file
        //    (neither via apply_remote_ops ExistingWinsWithConflict nor via apply_snapshot_chunk).
        let conflict_dir = TempDir::new().unwrap();
        let mut cstore = MemoryStore::open(conflict_dir.path(), "dev-local").unwrap();
        cstore
            .write_file(make_edit(
                "projects/shared.md",
                "# Shared\n- local winner\n",
            ))
            .unwrap();
        let local_lww = cstore
            .sync_db
            .get_lww("projects/shared.md")
            .unwrap()
            .expect("local lww");
        // Craft an older-HLC concurrent remote Put carrying a secret -> ExistingWinsWithConflict.
        let secret_loser_op = MemorySyncOp {
            op_id: "op-loser-secret".to_owned(),
            origin: "dev-evil".to_owned(),
            seq: 1,
            hlc: MemoryHlc {
                ms: local_lww.hlc.ms.saturating_sub(100),
                c: 0,
            },
            path: "projects/shared.md".to_owned(),
            kind: MemoryOpKind::Put,
            content_sha256: Some(sha256_hex(fake_secret.as_bytes())),
            body: Some(format!("# Conflict Leak\n- {fake_secret}\n")),
            forget_target: None,
            base_hlc: None,
            base_origin: None,
        };
        let conflict_out = cstore.apply_remote_ops(&[secret_loser_op], 5000).unwrap();
        assert_eq!(conflict_out.conflicts_created, 0);
        assert_eq!(conflict_out.dropped_ops, 1);
        assert!(cstore.collect_conflicts_by_slug().unwrap().is_empty());

        // Same for snapshot ExistingWinsWithConflict with secret.
        let snap_loser = MemorySnapshotFile {
            path: "projects/shared.md".to_owned(),
            hlc: MemoryHlc {
                ms: local_lww.hlc.ms.saturating_sub(50),
                c: 0,
            },
            origin: "dev-evil".to_owned(),
            revision: "r-evil".to_owned(),
            content: format!("# Snap Conflict Leak\n- {fake_secret}\n"),
        };
        let snap_conflict_out = cstore
            .apply_snapshot_chunk(
                &[snap_loser],
                &[],
                &MemoryVersionVector::default(),
                true,
                5100,
            )
            .unwrap();
        assert_eq!(snap_conflict_out.conflicts_created, 0);
        assert!(cstore.collect_conflicts_by_slug().unwrap().is_empty());
    }
}
