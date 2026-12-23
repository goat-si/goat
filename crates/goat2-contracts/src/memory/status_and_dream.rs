//! Memory status snapshots, dreaming consolidation contracts, turn receipts and bot note search results.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{
    MemoryBudgetSnapshot, MemoryEpisodicRetention, MemoryIndexState, MemoryMatchKind,
    MemorySemanticStatus,
};

/// Execution mode for Dreaming consolidation model selection.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDreamModelMode {
    /// Automatic priority chain (`gpt-6-luna` -> `claude-haiku-5-5` -> `gemini-4-hydrogen`
    /// -> lowest-tier lightweight sub-model -> Tier 0 deterministic fallback).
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
