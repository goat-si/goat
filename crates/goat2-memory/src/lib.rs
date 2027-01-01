//! GOAT 2 Markdown-first Memory Layer + Pen 2 Multi-Device Memory Sync Engine.
//!
//! Pure storage, indexing, search, forget, budget, and replication engine with no host/engine/UI
//! dependencies. Authoritative state lives in plain UTF-8 Markdown and JSONL files under `<root>`;
//! `.index/fts.sqlite` is delete-safe and rebuildable; `.sync/sync.sqlite` holds only bounded
//! replication state with anti-deadlock GC.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod archive;
pub mod bot_reset;
pub mod budget;
pub mod chunker;
pub mod compaction;
pub mod context;
pub mod episodic;
pub mod external;
pub mod forget;
pub mod history;
pub mod hlc;
pub mod index;
mod index_guard;
pub mod io;
pub mod l1_pressure;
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
mod sqlite_maintain;
pub mod sync_db;
pub mod taxonomy;
pub mod thread_entries;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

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
use crate::index_guard::{IndexGuard, may_index};
use crate::io::{
    atomic_remove, atomic_write, ensure_frontmatter_ulid, file_mtime_rfc3339, generate_ulid,
    has_git_dir, normalize_lf, now_ms, now_rfc3339, page_id_for_doc, parse_frontmatter,
    revision_for, safe_read_bytes, safe_read_to_string, sha256_hex, today_utc_date,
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

mod store_files;
mod store_history;
mod store_remember;
mod store_search;
mod store_snapshot;
mod store_sync;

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

    #[error(
        "forgotten content may remain in the write-ahead log of {db}: {reason}; memory maintenance retries the purge"
    )]
    WalPurgeIncomplete { db: String, reason: String },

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
    /// Memory v3 taxonomy routing for user scope. `None` keeps the pre-v3 target (`MEMORY.md`), so
    /// internal callers (dream L1 promotion) are unchanged; the `memory.remember` tool always sets it.
    pub taxonomy: Option<RememberTaxonomy>,
}

/// How a user-scope `memory.remember` is filed (docs/design/memory-v3-personal-assistant.md §4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RememberTaxonomy {
    pub category: goat2_contracts::MemoryCategory,
    /// Page name for an explicit category (a person, service, project or task list).
    pub subject: Option<String>,
    /// Frontmatter `kind` of a new entity page.
    pub entity_kind: Option<String>,
    /// Task due date `YYYY-MM-DD`.
    pub due: Option<String>,
    /// Task state; `None` is open.
    pub status: Option<goat2_contracts::MemoryTaskStatus>,
    /// Isolated bot owner: the fact goes to `bots/<botId>/<folder>/<slug>.md`, never to shared files.
    pub bot_id: Option<String>,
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
    /// The shard path of each episodic append that added entries, one per operation, including
    /// buffered operations this batch made contiguous.
    pub applied_episodic_paths: Vec<String>,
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
    index_guard: Mutex<IndexGuard>,
    vector_index: VectorIndex,
    sync_db: SyncDb,
    mutation_epoch: u64,
    last_compaction: Option<compaction::CompactionMark>,
    /// A forget could not truncate a write-ahead log yet (database, reason); maintenance retries
    /// until it does.
    wal_purge_pending: Option<(String, String)>,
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

        let mut store = Self {
            root,
            device_id: sync_db.device_id().to_owned(),
            config,
            index,
            index_guard: Mutex::default(),
            vector_index,
            sync_db,
            mutation_epoch: 0,
            last_compaction: None,
            wal_purge_pending: None,
        };
        store.resume_wal_purge()?;
        store.resume_pending_bot_resets()?;
        Ok(store)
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
    for dir_name in crate::paths::SCOPED_PAGE_DIRS
        .iter()
        .chain(&["bots", "threads", "episodic"])
    {
        let dir = root.join(dir_name);
        if dir.is_dir() && fs::read_dir(&dir)?.next().is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Id of the current single-bullet `<!-- mem:<id> ... -->` block whose text equals `text`
/// (whitespace collapsed), so remembering a fact again does not add a copy. Blocks under a
/// `## History` heading and unverified blocks never match: re-asserting them must add a current,
/// verified block.
fn find_memory_id_for_text(existing: &str, text: &str) -> Option<String> {
    let wanted = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if wanted.is_empty() {
        return None;
    }
    let lines: Vec<&str> = existing.lines().collect();
    let mut in_history = false;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if let Some(title) = trimmed.strip_prefix("## ") {
            in_history = title.trim().to_ascii_lowercase().starts_with("history");
            continue;
        }
        if trimmed.starts_with("# ") {
            in_history = false;
            continue;
        }
        if in_history || trimmed.to_ascii_lowercase().contains("unverified") {
            continue;
        }
        let Some(rest) = trimmed
            .strip_prefix("<!-- mem:")
            .filter(|_| trimmed.ends_with("-->"))
        else {
            continue;
        };
        let id = rest
            .trim_end_matches("-->")
            .split_whitespace()
            .next()
            .unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let body: Vec<&str> = lines[i + 1..]
            .iter()
            .map(|l| l.trim())
            .take_while(|t| !t.is_empty() && !t.starts_with("<!-- mem:") && !t.starts_with('#'))
            .collect();
        let [only] = body.as_slice() else {
            continue;
        };
        let Some(stored) = only.strip_prefix("- ") else {
            continue;
        };
        if stored.split_whitespace().collect::<Vec<_>>().join(" ") == wanted {
            return Some(id.to_owned());
        }
    }
    None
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

    // A new block is a current fact: it goes before the first `## History` heading, never into it.
    let history_at = lines.iter().position(|l| {
        l.trim()
            .strip_prefix("## ")
            .is_some_and(|t| t.trim().to_ascii_lowercase().starts_with("history"))
    });
    if let Some(at) = history_at {
        let mut head: Vec<&str> = lines[..at].to_vec();
        while head.last().is_some_and(|l| l.trim().is_empty()) {
            head.pop();
        }
        let mut out = head.join("\n");
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(new_block);
        out.push_str("\n\n");
        out.push_str(&lines[at..].join("\n"));
        out.push('\n');
        return (out, false);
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
        MemoryFileKind::Entity => "entity",
        MemoryFileKind::Work => "work",
        MemoryFileKind::Playbook => "playbook",
        MemoryFileKind::Task => "task",
        MemoryFileKind::External => "external",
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
    episodic_merges: Vec<String>,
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
mod watcher_sync_tests;

/// The build script's static ONNX Runtime glibc check (build.rs includes the same file), compiled here for its tests.
#[cfg(test)]
mod static_ort_glibc;
