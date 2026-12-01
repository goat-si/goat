//! Wire and disk contracts for the GOAT 2 memory layer.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Scope of a remembered fact or search query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    User,
    Project,
    Thread,
}

/// Classification of a file inside the memory store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFileKind {
    L1,
    Project,
    Concept,
    Agent,
    People,
    Site,
    Thread,
    Episodic,
    Conflict,
    Tombstone,
}

/// Effective access ceiling for memory tools (`None < Read < ReadWrite`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAccessCeiling {
    None,
    Read,
    ReadWrite,
}

/// How a memory search hit matched the query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryMatchKind {
    Exact,
    Fts,
}

/// Reason a memory search stopped before scanning every file completely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryIncompleteReason {
    IndexBuilding,
    IndexUnavailable,
    TimeBudget,
    ByteBudget,
    ResultCap,
}

/// State of the derived full-text memory index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryIndexState {
    Ready,
    Building,
    Stale,
    Error,
}

/// Summary row for a file in the memory store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFileEntry {
    pub path: String,
    pub kind: MemoryFileKind,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub bytes: u64,
    pub revision: String,
    pub updated_at: String,
    pub synced: bool,
    pub virtual_merged: bool,
    pub has_conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provenance: Option<String>,
}

/// One historical revision of a memory file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHistoryEntry {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_revision: Option<String>,
    pub at: String,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
    pub content: String,
}

/// Full contents and metadata of a memory file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFileDocument {
    pub path: String,
    pub kind: MemoryFileKind,
    pub content: String,
    pub revision: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub bytes: u64,
    pub updated_at: String,
    pub synced: bool,
    pub virtual_merged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub history: Option<Vec<MemoryHistoryEntry>>,
    #[serde(default)]
    pub conflicts: Vec<String>,
}

/// One ranked match from a memory search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchHit {
    pub path: String,
    pub kind: MemoryFileKind,
    pub line: u32,
    pub end_line: u32,
    pub excerpt: String,
    pub match_kind: MemoryMatchKind,
    #[serde(with = "crate::serde_util::safe_i64")]
    #[ts(as = "i64")]
    #[schemars(with = "i64")]
    pub score: i64,
    pub revision: String,
    pub updated_at: String,
}

/// Result of searching the memory store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchResult {
    pub query: String,
    #[serde(default)]
    pub hits: Vec<MemorySearchHit>,
    pub incomplete: bool,
    #[serde(default)]
    pub incomplete_reasons: Vec<MemoryIncompleteReason>,
    pub scanned_files: u32,
}

/// Result of creating or editing a memory file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEditResult {
    pub path: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_revision: Option<String>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub bytes: u64,
    pub created: bool,
}

/// Result of remembering a structured fact into memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRememberResult {
    pub memory_id: String,
    pub path: String,
    pub revision: String,
    pub scope: MemoryScope,
    pub replaced: bool,
}

/// Result of forgetting a memory target and emitting a tombstone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryForgetResult {
    pub tombstone_id: String,
    #[serde(default)]
    pub removed_files: Vec<String>,
    #[serde(default)]
    pub updated_files: Vec<String>,
    pub scrubbed_history_entries: u32,
    pub purged_ops: u32,
    pub removed_conflicts: u32,
    pub noop: bool,
}

/// Provenance pointer back to a source thread or message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySourceRef {
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub excerpt: Option<String>,
}

/// Result of resolving provenance sources for a memory file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySourceResult {
    pub path: String,
    pub revision: String,
    #[serde(default)]
    pub sources: Vec<MemorySourceRef>,
}

/// Live storage budget accounting for memory files, history, index, and sync state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryBudgetSnapshot {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub files_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub files_target_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub files_hard_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub history_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub index_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub sync_journal_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub sync_journal_target_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub sync_journal_hard_bytes: u64,
    pub inbox_ops: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub inbox_bytes: u64,
    pub over_target: bool,
    pub over_hard_cap: bool,
}

/// Live status snapshot for the memory subsystem and its multi-device sync engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStatusSnapshot {
    pub enabled: bool,
    pub sync_enabled: bool,
    pub device_id: String,
    pub file_count: u32,
    pub conflict_count: u32,
    pub tombstone_count: u32,
    pub index_state: MemoryIndexState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub index_error: Option<String>,
    pub budget: MemoryBudgetSnapshot,
    pub sync: crate::memory_sync::MemorySyncStatusSnapshot,
    pub updated_at: String,
}

/// Result of running memory and sync journal compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryCompactResult {
    pub journal_deleted_ops: u32,
    pub inbox_pruned_ops: u32,
    pub history_trimmed_entries: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub reclaimed_bytes: u64,
    pub budget: MemoryBudgetSnapshot,
}

/// Result of rebuilding the derived memory FTS index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRebuildIndexResult {
    pub indexed_files: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub duration_ms: u64,
    pub index_state: MemoryIndexState,
}

/// Lifecycle state of an incremental memory consolidation (dreaming) run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDreamStatus {
    Idle,
    Running,
    Completed,
    Skipped,
    Failed,
}

/// Classification of a conflict or rejection detected during memory consolidation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDreamConflictKind {
    Contradiction,
    Superseded,
    UnverifiedClaim,
    Duplicate,
}

/// Structured conflict or verification rejection emitted by a dreaming consolidation run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDreamConflict {
    pub path: String,
    pub kind: MemoryDreamConflictKind,
    pub existing_fact: String,
    pub candidate_fact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_turn_id: Option<String>,
    pub resolution: String,
}

/// Per-thread ground-truth watermark tracking incremental consolidation progress.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDreamWatermark {
    pub thread_id: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub last_processed_seq: u64,
    pub last_processed_at: String,
    pub verified_fact_count: u32,
}

/// Summary report emitted by one bounded memory consolidation (dreaming) cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDreamReport {
    pub run_id: String,
    pub status: MemoryDreamStatus,
    pub started_at: String,
    pub finished_at: String,
    pub threads_scanned: u32,
    pub turns_scanned: u32,
    pub facts_extracted: u32,
    pub facts_verified: u32,
    pub facts_rejected_unverified: u32,
    pub facts_written: u32,
    pub duplicates_pruned: u32,
    pub stale_entries_decayed: u32,
    #[serde(default)]
    pub conflicts: Vec<MemoryDreamConflict>,
    #[serde(default)]
    pub watermarks: Vec<MemoryDreamWatermark>,
    pub bounded: bool,
}

/// Kind of memory interaction recorded for a turn receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnMemoryEntryKind {
    Recalled,
    Provided,
    Read,
    Write,
    Forgotten,
}

/// One memory access or mutation recorded inside a turn receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnMemoryReceiptEntry {
    pub id: String,
    pub kind: TurnMemoryEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision_id: Option<String>,
    pub recorded_at: String,
}

/// Structured per-turn memory provenance receipt rendered by the UI turn-memory card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnMemoryReceipt {
    pub thread_id: String,
    pub turn_id: String,
    #[serde(default)]
    pub entries: Vec<TurnMemoryReceiptEntry>,
    #[serde(default)]
    pub recalled_ids: Vec<String>,
    #[serde(default)]
    pub written_ids: Vec<String>,
    pub truncated: bool,
    pub incomplete: bool,
    pub updated_at: String,
}

/// One ranked hit from a bot-scoped unified BM25/CJK note search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotNoteSearchHit {
    pub bot_id: String,
    pub scope: String,
    pub note_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub date: Option<String>,
    pub text: String,
    #[serde(with = "crate::serde_util::safe_i64")]
    #[ts(as = "i64")]
    #[schemars(with = "i64")]
    pub score: i64,
    pub match_kind: MemoryMatchKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<String>,
}

/// Result of searching one bot's standing notes through the unified memory index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotNoteSearchResult {
    pub bot_id: String,
    pub query: String,
    #[serde(default)]
    pub hits: Vec<BotNoteSearchHit>,
    pub total_notes: u32,
    pub active_notes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<String>,
    pub incomplete: bool,
}
