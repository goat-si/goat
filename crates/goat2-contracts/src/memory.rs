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
    Machine,
    Company,
    Concept,
    Agent,
    People,
    Site,
    Bot,
    Routine,
    Thread,
    Episodic,
    Conflict,
    Tombstone,
    /// `entities/<slug>.md` (Memory v3): a person, organization, school, course, service or place.
    Entity,
    /// `work/<slug>.md` (Memory v3): a non-coding project, class, contract or life project.
    Work,
    /// `playbooks/<slug>.md` (Memory v3): a recurring procedure or service usage rule.
    Playbook,
    /// `tasks/<slug>.md` (Memory v3): a ledger of commitments and action items.
    Task,
    /// A file from an external read-only markdown folder (`external/<sourceId>/<relPath>`); never
    /// a file of the memory store itself.
    External,
}

/// Where `memory.remember` files a user-scope fact (Memory v3 taxonomy).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCategory {
    /// The host classifies the fact against `TAXONOMY.md`; unclassified facts go to `MEMORY.md`.
    #[default]
    Auto,
    /// `MEMORY.md` (operating rules and lasting preferences), the pre-v3 target.
    Rules,
    /// `entities/<subject>.md`.
    Entity,
    /// `work/<subject>.md`.
    Work,
    /// `playbooks/<subject>.md`.
    Playbook,
    /// `tasks/<list>.md` (`tasks/open.md` by default).
    Task,
}

/// State of a task item in `tasks/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTaskStatus {
    Open,
    Done,
    Cancelled,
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
    Semantic,
    Hybrid,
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
    /// Human label for the file (frontmatter `title:`/`name:`, the first `# ` heading, or the
    /// host's project name / thread title / bot name for `projects/<key>.md`, `threads/<id>.md`
    /// and `bots/<id>/...`). Absent when nothing better than the path is known; the path stays
    /// the file's identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Short context under the title (e.g. `Routine · Ops bot`, the episodic date).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subtitle: Option<String>,
    /// First fact or line of the page body, clipped, for previews.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<String>,
    /// Frontmatter `kind` of an `entities/` page (`person`, `org`, `school`, `course`, `service`,
    /// `place`, ...), so clients can filter people and organizations without reading each file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub entity_kind: Option<String>,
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
    /// Set on hits from an external read-only markdown folder (`kind: external`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_source: Option<MemoryExternalSourceRef>,
}

/// Provenance of a search hit from an external read-only markdown folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryExternalSourceRef {
    pub source_id: String,
    pub label: String,
}

/// State of one external read-only markdown folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryExternalSourceState {
    /// Indexed; search and recall read it.
    Ready,
    /// An index pass is running.
    Indexing,
    /// The last pass failed (see `error`); earlier rows stay searchable.
    Error,
    /// The folder is gone, moved, or no longer passes validation; its rows are not searched.
    Missing,
}

/// Files an index pass left out, by reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryExternalSkipCounts {
    /// Over the per-file size cap.
    pub too_large: u32,
    /// The secret scanner fired; the file is never indexed.
    pub secret: u32,
    /// Inside a hidden, credential or system folder.
    pub denied: u32,
    /// Symlinks (never followed).
    pub symlink: u32,
    /// Not UTF-8 text, or failed the open-handle identity check.
    pub unreadable: u32,
    /// Forgotten with `memory.forget`.
    pub forgotten: u32,
    /// The file or byte cap stopped the walk early.
    pub truncated: bool,
}

/// One registered external read-only markdown folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryExternalSourceStatus {
    pub id: String,
    pub label: String,
    /// Absolute folder path on the machine that owns the memory store.
    pub path: String,
    pub added_at: String,
    pub state: MemoryExternalSourceState,
    pub file_count: u32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub indexed_bytes: u64,
    #[serde(default)]
    pub skipped: MemoryExternalSkipCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_indexed_at: Option<String>,
    /// Stable error code of the last failed pass or validation (`external_source_*`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// Every registered external folder, answered by each external source command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryExternalSourcesResult {
    #[serde(default)]
    pub sources: Vec<MemoryExternalSourceStatus>,
    /// False on hosts that cannot read external folders safely (non-Unix); add is refused there.
    pub supported: bool,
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
    /// Taxonomy folder the fact was filed under (absent for project and thread scope).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category: Option<MemoryCategory>,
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
    /// External read-only files (`external/<sourceId>/<relPath>`) dropped from memory search; the
    /// files themselves are never changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub external_untouched: Vec<String>,
}

/// Result of resetting a single bot's durable memory (`bots/<botId>/*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotMemoryResetResult {
    pub bot_id: crate::BotId,
    #[serde(default)]
    pub removed_files: Vec<String>,
    pub removed_count: u32,
    pub scrubbed_history_entries: u32,
    pub sessions_invalidated: u32,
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

/// Retention window for daily episodic memory shards.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
pub enum MemoryEpisodicRetention {
    #[serde(rename = "never")]
    Never,
    #[serde(rename = "30d")]
    Days30,
    #[default]
    #[serde(rename = "90d")]
    Days90,
}

/// Runtime lifecycle state of the local semantic search embedding model.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MemorySemanticState {
    Disabled,
    #[default]
    NotDownloaded,
    Downloading,
    ReadyWarm,
    ReadyUnloaded,
    FallbackFtsOnly,
    Error,
}

/// Live status for local semantic search (`hotchpotch/bekko-embedding-v1-a8m`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryVectorBuildStatus {
    pub reason: String,
    pub provider: String,
    pub items: u32,
    pub chunks: u32,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemorySemanticStatus {
    pub enabled: bool,
    pub state: MemorySemanticState,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub download_percent: Option<u8>,
    pub indexed_chunks: u32,
    pub stale_files: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_built_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub vector_build: Option<MemoryVectorBuildStatus>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub ram_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

impl Default for MemorySemanticStatus {
    fn default() -> Self {
        Self {
            enabled: false,
            state: MemorySemanticState::NotDownloaded,
            model_id: "hotchpotch/bekko-embedding-v1-a8m".to_owned(),
            download_percent: None,
            indexed_chunks: 0,
            stale_files: 0,
            last_built_at: None,
            vector_build: None,
            ram_bytes: 0,
            error: None,
        }
    }
}

/// Kind of run recorded in `.history/runs.jsonl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryHistoryRunKind {
    Extraction,
    Dreaming,
    Edit,
    Remove,
    Revert,
}

/// Per-file summary and unified diff inside a recorded history run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHistoryRunFileDiff {
    pub page_id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_revision: Option<String>,
    pub unified_diff: String,
    pub facts_added: u32,
    pub facts_moved_to_history: u32,
    pub facts_removed: u32,
}

/// Day-grouped or individual run manifest recorded in `.history/runs.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHistoryRun {
    pub run_id: String,
    pub kind: MemoryHistoryRunKind,
    pub at: String,
    pub actor: String,
    pub device_id: String,
    pub summary: String,
    pub revertible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reverted_by: Option<String>,
    #[serde(default)]
    pub files: Vec<MemoryHistoryRunFileDiff>,
}

/// Outcome of a 3-way reverse-merge revert of a recorded history run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRevertResult {
    pub revert_run_id: String,
    pub target_run_id: String,
    #[serde(default)]
    pub restored_files: Vec<String>,
    pub skipped_tombstoned: u32,
    #[serde(default)]
    pub merged_with_later_edits: Vec<String>,
}

/// Outcome of a revertible memory page removal (`memory_remove_file`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRemoveResult {
    pub path: String,
    /// The revertible `remove` run recorded in `.history/runs.jsonl`.
    pub run_id: String,
    pub removed: bool,
}

/// Accounting for one independent slot inside the frozen L1 prompt context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEffectivePromptSlot {
    pub slot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    pub chars_used: u32,
    pub chars_budget: u32,
    pub truncated_chars: u32,
    pub included: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// Preview of the exact frozen L1 system prompt block for shared or per-bot scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEffectivePromptPreview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_id: Option<String>,
    pub exclude_shared_memory: bool,
    pub l1_hash: String,
    #[serde(default)]
    pub slots: Vec<MemoryEffectivePromptSlot>,
    pub rendered: String,
}

/// Execution mode for Dreaming consolidation model selection.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDreamModelMode {
    /// Automatic priority chain (`gpt-6-luna` -> `claude-haiku-5-5` -> `gemini-4-hydrogen`
    /// -> T3-style lowest-tier lightweight sub-model -> Tier 0 deterministic fallback).
    #[default]
    Auto,
    /// Explicitly pinned provider/model chosen by the person via the Memory tab model picker.
    Pinned,
    /// Deterministic Tier 0 compaction only (zero LLM / agent calls).
    DeterministicOnly,
}

/// Persisted Dreaming model selection preference (`HostSettings.memoryDreamModel`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDreamModelConfig {
    #[serde(default)]
    pub mode: MemoryDreamModelMode,
    /// Explicit provider/model selection used when `mode == Pinned` (exact `ModelSelection` shape).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selection: Option<crate::ModelSelection>,
}

/// Staged L1 (`MEMORY.md` or `USER.md`) update awaiting explicit user approval before committing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPendingL1Approval {
    pub run_id: String,
    pub at: String,
    pub base_sha256: String,
    pub proposed_content: String,
    pub unified_diff: String,
    /// Target L1 file path (`"MEMORY.md"` or `"USER.md"`). Absent means `"MEMORY.md"` for legacy compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
}

/// Outcome of approving or rejecting a staged `MEMORY.md` dreaming proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPendingL1ActionResult {
    pub approved: bool,
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<String>,
}

/// Per-device purge progress for one permanent forget tombstone (`N/M devices`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTombstonePurgeProgress {
    pub tombstone_id: String,
    #[serde(default)]
    pub acked_devices: Vec<String>,
    pub total_devices: u32,
    #[serde(default)]
    pub pending_devices: Vec<String>,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub memory_root_path: String,
    #[serde(default)]
    #[ts(optional, as = "Option<MemorySemanticStatus>")]
    pub semantic: MemorySemanticStatus,
    #[serde(default)]
    #[ts(optional, as = "Option<MemoryEpisodicRetention>")]
    pub episodic_retention: MemoryEpisodicRetention,
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub dream_enabled: bool,
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub dream_require_l1_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_leader_device: Option<String>,
    #[serde(default)]
    #[ts(optional, as = "Option<u32>")]
    pub dream_pending_sessions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_stage: Option<String>,
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub has_git_dir: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_l1_approval: Option<MemoryPendingL1Approval>,
    /// All staged L1 (`MEMORY.md`, `USER.md`) dreaming approvals awaiting review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<MemoryPendingL1Approval>>")]
    pub pending_l1_approvals: Vec<MemoryPendingL1Approval>,
    /// Persisted Dreaming model preference (`auto` | `pinned` | `deterministic_only`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_model: Option<MemoryDreamModelConfig>,
    /// Live resolved `providerInstanceId/model` that Dreaming will use now (when Agentic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_resolved_model: Option<String>,
    /// Live resolved execution mode (`"agentic"` or `"deterministic"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_resolved_mode: Option<String>,
    /// Honest reason when Dreaming resolves to deterministic fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_fallback_reason: Option<String>,
    /// Execution tier of the most recent Dreaming run (`"agentic"`, `"semantic"`, `"deterministic"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_last_run_tier: Option<String>,
    /// Exact `providerInstanceId/model` used by the most recent Dreaming run, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_last_run_model: Option<String>,
    /// Concise telemetry summary of the most recent Dreaming run (turns, duration, usage).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dream_last_run_summary: Option<String>,
    /// Recently settled Dreaming runs, newest first (at most `MEMORY_DREAM_RECENT_OUTCOMES_MAX`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::MemoryDreamRunOutcome>>")]
    pub dream_recent_outcomes: Vec<crate::MemoryDreamRunOutcome>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<MemoryTombstonePurgeProgress>>")]
    pub tombstone_purge_progress: Vec<MemoryTombstonePurgeProgress>,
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
    pub deferred_contradictions: u32,
    #[serde(default)]
    pub conflicts: Vec<MemoryDreamConflict>,
    #[serde(default)]
    pub watermarks: Vec<MemoryDreamWatermark>,
    pub bounded: bool,
    /// Execution tier that ran (`"agentic"`, `"semantic"`, or `"deterministic"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub executed_tier: Option<String>,
    /// Exact `providerInstanceId/model` executed, when an LLM/agent ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolved_model: Option<String>,
    /// Honest fallback reason when Dreaming fell back to deterministic mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_reason: Option<String>,
    /// Number of agent turns/steps executed during an Agentic Dreaming run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_turns: Option<u32>,
    /// Total wall-clock duration of the run in milliseconds.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub duration_ms: Option<u64>,
    /// Concise usage/telemetry summary (turns, duration, tokens when reported).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub usage_summary: Option<String>,
}

/// A staged L1 (`MEMORY.md` or `USER.md`) dreaming update awaiting a person's review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDreamPendingApproval {
    pub run_id: String,
    pub at: String,
    pub base_sha256: String,
    pub proposed_content: String,
    pub unified_diff: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// All staged L1 approvals (`MEMORY.md` and/or `USER.md`) for this dreaming run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approvals: Option<Vec<MemoryPendingL1Approval>>,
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
