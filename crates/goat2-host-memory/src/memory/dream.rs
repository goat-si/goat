//! Auto-summarizer, fact-checked dreaming consolidation engine, watermark persistence,
//! conflict resolution, stale-entry decay, and background scheduler hook.
//!
//! All consolidation writes pass through [`MemoryService`] so secret refusal,
//! anti-resurrection tombstones, history, derived FTS indexing, and multi-device
//! sync stay consistent.

pub use goat2_contracts::limits::{
    MEMORY_BOT_L1_MAX_CHARS, MEMORY_DREAM_INTERVAL_SECS, MEMORY_DREAM_MAX_ENTRIES_PER_RUN,
    MEMORY_DREAM_MIN_SESSIONS, MEMORY_RULES_L1_MAX_CHARS, MEMORY_USER_L1_MAX_CHARS,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Days, NaiveDate, SecondsFormat, Utc};
use goat2_contracts::limits::{MEMORY_SHRINK_GATE_MAX_DROP_PERCENT, MEMORY_SHRINK_GATE_MIN_BYTES};
use goat2_contracts::{
    MemoryDreamConflict, MemoryDreamConflictKind, MemoryDreamReport, MemoryDreamStatus,
    MemoryDreamWatermark, MemoryEpisodicRetention, MemoryFileKind, MemoryHistoryRunKind,
    MemoryPendingL1Approval, MemoryScope,
};
use goat2_memory::forget::{ForgetTombstone, append_tombstone, read_tombstones};
use goat2_memory::paths::{resolve_no_symlinks, sanitize_label_slug, sanitize_slug};
use goat2_memory::search::strip_hangul_suffix;
use goat2_memory::secrets::scan_for_secrets;
use goat2_memory::{EditRequest, MemoryError, RememberRequest, WriteV2Options};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, watch};
use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use super::boilerplate::{TurnOriginKind, is_mostly_boilerplate, strip_orchestration_boilerplate};
use super::extract::{EpisodicProvenance, scan_for_secrets_and_pii};
use super::service::{FamilyWrite, FamilyWriteOutcome, MemoryService};

#[cfg(test)]
mod family_tests;
mod page_family;
mod topic_routing;

use page_family::PageFamily;
use topic_routing::ConceptFactIndex;

mod apply;
mod bullets;
mod candidates;
mod claim_gate;
mod cycle;
mod episodic;
mod maintenance;
mod recovery;
mod scheduler;
mod sentences;
mod stores;
mod tokens;
mod topics;
mod transaction;

use apply::*;
use bullets::*;
pub use candidates::*;
pub use claim_gate::*;
use cycle::*;
pub use episodic::*;
use maintenance::*;
pub use scheduler::*;
pub use sentences::*;
pub use stores::*;
use tokens::*;
use topics::*;

const DREAM_ACTOR: &str = "memory-dream";
const WATERMARK_DIR: &str = ".dream";
const WATERMARK_REL_PATH: &str = ".dream/watermarks.json";
const DREAM_CURSOR_REL_PATH: &str = ".dream/cursor.json";
const DREAM_PENDING_L1_REL_PATH: &str = ".dream/pending_l1_approval.json";
const WATERMARK_SCHEMA_VERSION: u32 = 1;
const CURSOR_SCHEMA_VERSION: u32 = 1;
const MAX_CANDIDATE_CHARS: usize = 400;
/// On-disk maintenance threshold, independent of the smaller prompt slot budget.
pub const L1_MAX_CHARS: usize = 12_000;
pub const L1_DEMOTION_TARGET_CHARS: usize = 10_800;
pub const CONTRADICTION_SHARE_MAX: f64 = 0.20;
pub const MIN_ENTRIES_FOR_CONTRADICTION_CAP: usize = 5;

fn contradiction_limit(live: usize) -> usize {
    if live < MIN_ENTRIES_FOR_CONTRADICTION_CAP {
        1
    } else {
        live / 5
    }
}

fn count_live_bullets(content: &str) -> usize {
    let mut history = false;
    let mut count = 0;
    for line in content.lines() {
        if line.trim().starts_with("## ") {
            history = line.trim() == "## History";
        }
        if !history && is_bullet_line(line) {
            count += 1;
        }
    }
    count
}

fn supersede_remainder(old: &str, subject: &str) -> Option<String> {
    let subject = subject.trim().to_lowercase();
    if subject.is_empty() {
        return None;
    }
    let clauses: Vec<&str> = old
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if clauses.len() < 2 || !clauses.iter().any(|c| c.to_lowercase().contains(&subject)) {
        return None;
    }
    let remaining = clauses
        .into_iter()
        .filter(|c| !c.to_lowercase().contains(&subject))
        .collect::<Vec<_>>()
        .join("; ");
    (!remaining.is_empty()).then_some(remaining)
}

/// Bounded execution parameters for one dreaming consolidation cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct DreamConfig {
    pub max_threads_per_run: usize,
    pub max_turns_per_run: usize,
    pub max_facts_per_run: usize,
    pub max_bytes_per_run: usize,
    pub stale_decay_days: u64,
    pub min_grounding_ratio: f64,
    pub dry_run: bool,
}

impl Default for DreamConfig {
    fn default() -> Self {
        Self {
            max_threads_per_run: 32,
            max_turns_per_run: 256,
            max_facts_per_run: 32,
            max_bytes_per_run: 64 * 1024,
            stale_decay_days: 90,
            min_grounding_ratio: 0.70,
            dry_run: false,
        }
    }
}

/// Author role of a ground-truth turn passed into the dreaming engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamTurnRole {
    User,
    Assistant,
    System,
}

/// One ground-truth conversational turn available for incremental consolidation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamTurn {
    pub seq: u64,
    pub turn_id: String,
    pub role: DreamTurnRole,
    pub text: String,
    pub timestamp: String,
}

/// Ground-truth turn batch for one thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamThreadInput {
    pub thread_id: String,
    pub project_key: Option<String>,
    pub scope: MemoryScope,
    pub turns: Vec<DreamTurn>,
    #[serde(default)]
    pub source_kind: TurnOriginKind,
}

/// Source providing ground-truth thread turns to a background dreaming scheduler.
pub trait DreamTurnSource: Send + Sync {
    fn collect_threads(&self) -> Vec<DreamThreadInput>;
}

/// Live stage of a 4-stage transactional dreaming run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DreamStage {
    Collect,
    Consolidate,
    Gate,
    Commit,
}

impl DreamStage {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Collect => "collect",
            Self::Consolidate => "consolidate",
            Self::Gate => "gate",
            Self::Commit => "commit",
        }
    }
}

/// Result of querying the single-leader oracle for Home-leader dreaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamLeaderStatus {
    pub is_leader: bool,
    pub leader_device: Option<String>,
    pub raft_term: Option<u64>,
    pub reason: String,
}

/// Oracle determining whether this device is the single Home/control-plane dreaming leader.
#[async_trait]
pub trait DreamLeaderOracle: Send + Sync {
    async fn leader_status(&self) -> DreamLeaderStatus;
}

/// Default standalone leader oracle (local device is Home leader when Pen sync is off or 0 peers bound).
#[derive(Debug, Clone)]
pub struct LocalStandaloneLeaderOracle {
    device_id: String,
}

impl LocalStandaloneLeaderOracle {
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
        }
    }
}

#[async_trait]
impl DreamLeaderOracle for LocalStandaloneLeaderOracle {
    async fn leader_status(&self) -> DreamLeaderStatus {
        DreamLeaderStatus {
            is_leader: true,
            leader_device: Some(self.device_id.clone()),
            raft_term: None,
            reason: "standalone_local_home".to_owned(),
        }
    }
}

/// RAII drop guard ensuring `MemoryDreamEngine::running`, `cancel_flag`, and `stage_tx` are cleared.
struct RunningGuard<'a> {
    flag: &'a AtomicBool,
    cancel_flag: &'a AtomicBool,
    stage_tx: &'a watch::Sender<Option<DreamStage>>,
}

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.stage_tx.send_replace(None);
        self.flag.store(false, Ordering::SeqCst);
    }
}

/// Bounded, fact-checked memory consolidation (dreaming) engine.
pub struct MemoryDreamEngine {
    memory_root: PathBuf,
    config: DreamConfig,
    extractor: Arc<dyn CandidateExtractor>,
    running: AtomicBool,
    cancel_flag: Arc<AtomicBool>,
    stage_tx: watch::Sender<Option<DreamStage>>,
    leader_oracle: Mutex<Arc<dyn DreamLeaderOracle>>,
    last_report: Mutex<Option<MemoryDreamReport>>,
    pending_l1_lock: tokio::sync::Mutex<()>,
}

impl MemoryDreamEngine {
    /// Creates an engine using the built-in [`DeterministicTurnExtractor`].
    pub fn new(memory_root: PathBuf, config: DreamConfig) -> Self {
        Self::with_extractor(memory_root, config, Arc::new(DeterministicTurnExtractor))
    }

    /// Creates an engine with a custom [`CandidateExtractor`] (for testing or specialization).
    pub fn with_extractor(
        memory_root: PathBuf,
        config: DreamConfig,
        extractor: Arc<dyn CandidateExtractor>,
    ) -> Self {
        let (stage_tx, _) = watch::channel(None);
        Self {
            memory_root,
            config,
            extractor,
            running: AtomicBool::new(false),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            stage_tx,
            leader_oracle: Mutex::new(Arc::new(LocalStandaloneLeaderOracle::new("local"))),
            last_report: Mutex::new(None),
            pending_l1_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Replaces the single-leader oracle (e.g., wiring [`HostDreamLeaderOracle`] in `core/mod.rs`).
    pub fn set_leader_oracle(&self, oracle: Arc<dyn DreamLeaderOracle>) {
        *self.leader_oracle.lock().unwrap_or_else(|p| p.into_inner()) = oracle;
    }

    /// Returns the currently configured leader oracle.
    pub fn leader_oracle(&self) -> Arc<dyn DreamLeaderOracle> {
        self.leader_oracle
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Queries the single-leader oracle for current Home leader status.
    pub async fn leader_status(&self) -> DreamLeaderStatus {
        let oracle = self.leader_oracle();
        oracle.leader_status().await
    }

    /// Returns the live stage of an active transactional dream run, if running.
    pub fn current_stage(&self) -> Option<DreamStage> {
        *self.stage_tx.borrow()
    }

    /// Subscribes to live 4-stage dreaming progress updates (`Collect -> Consolidate -> Gate -> Commit`).
    pub fn watch_stage(&self) -> watch::Receiver<Option<DreamStage>> {
        self.stage_tx.subscribe()
    }

    /// Requests cancellation of an in-flight dreaming run. Returns `true` if a dream was active.
    pub fn cancel_current_dream(&self) -> bool {
        if self.running.load(Ordering::SeqCst) {
            self.cancel_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    /// Returns the `.dream/cursor.json` sidecar store.
    pub fn cursor_store(&self) -> DreamCursorStore {
        DreamCursorStore::new(self.memory_root.clone())
    }

    /// Returns the engine's configured memory root directory.
    pub fn memory_root(&self) -> &Path {
        &self.memory_root
    }

    /// Returns the engine's default [`DreamConfig`].
    pub fn config(&self) -> &DreamConfig {
        &self.config
    }

    /// Returns `true` if a consolidation cycle is currently executing.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Returns the most recently completed or skipped report, if any.
    pub fn last_report(&self) -> Option<MemoryDreamReport> {
        self.last_report
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Returns the watermark store associated with this engine.
    pub fn watermark_store(&self) -> DreamWatermarkStore {
        DreamWatermarkStore::new(self.memory_root.clone())
    }
}

// ---------------------------------------------------------------------------
// Target file parsing, conflict resolution, and maintenance
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ParsedBullet {
    comment_line: Option<String>,
    memory_id: Option<String>,
    owned_by_dream: bool,
    pinned: bool,
    dream_date: Option<NaiveDate>,
    raw_lines: Vec<String>,
    clean_text: String,
    subject: String,
    polarity_negative: bool,
}

#[derive(Debug, Clone)]
struct CachedTargetFile {
    path: String,
    revision: Option<String>,
    content: String,
    bullets: Vec<ParsedBullet>,
}

#[derive(Debug, Default)]
struct MaintenanceOutcome {
    duplicates_pruned: u32,
    stale_entries_decayed: u32,
    bounded: bool,
}

struct MaintenancePlan {
    rendered: String,
    duplicates_pruned: u32,
    stale_entries_decayed: u32,
    bounded: bool,
}

/// Staged `MEMORY.md` update waiting for 1-click user approval when
/// `HostSettings::memory_dream_require_l1_approval == true`.
pub type PendingL1Approval = MemoryPendingL1Approval;

/// Options controlling a transactional Memory v2 dream run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionalDreamOptions {
    pub dry_run: bool,
    pub force: bool,
    pub require_l1_approval: bool,
    pub episodic_retention: MemoryEpisodicRetention,
    pub max_entries_per_run: usize,
    pub auto_interval_secs: u64,
    pub auto_min_sessions: u32,
}

impl Default for TransactionalDreamOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            force: false,
            require_l1_approval: true,
            episodic_retention: MemoryEpisodicRetention::Days90,
            max_entries_per_run: MEMORY_DREAM_MAX_ENTRIES_PER_RUN,
            auto_interval_secs: MEMORY_DREAM_INTERVAL_SECS,
            auto_min_sessions: MEMORY_DREAM_MIN_SESSIONS,
        }
    }
}

/// One committed (or dry-run) file mutation produced by a transactional dream run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DreamRunFileChange {
    pub path: String,
    pub before_content: String,
    pub after_content: String,
    pub before_revision: Option<String>,
    pub after_revision: Option<String>,
    pub unified_diff: String,
    pub facts_added: u32,
    pub facts_moved_to_history: u32,
    pub facts_removed: u32,
}

/// Rich outcome of a transactional Memory v2 dream run.
#[derive(Debug, Clone)]
pub struct TransactionalDreamResult {
    pub report: MemoryDreamReport,
    pub dream_epoch: u64,
    pub entries_consumed: usize,
    pub pruned_episodic_shards: u32,
    pub pending_l1_approval: Option<PendingL1Approval>,
    pub file_changes: Vec<DreamRunFileChange>,
    pub cancelled: bool,
    pub note: Option<String>,
}

/// Recovery summary returned by [`MemoryDreamEngine::recover_incomplete_dreams`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DreamRecoverySummary {
    pub rolled_back_runs: Vec<String>,
    pub rolled_forward_runs: Vec<String>,
    pub cleaned_runs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StagingState {
    Staged,
    Committing,
    Committed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedFileEntry {
    path: String,
    staged_rel: String,
    base_sha256: String,
    new_sha256: String,
    is_l1: bool,
    /// Main page of the page family; recovery stops a family at its first member it cannot
    /// roll forward (members are staged in dependency order).
    #[serde(default)]
    family: Option<String>,
    #[serde(default)]
    allow_shrink: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DreamStagingManifest {
    run_id: String,
    epoch: u64,
    state: StagingState,
    created_at: String,
    entries: Vec<StagedFileEntry>,
}

/// One parsed episodic entry collected from `episodic/YYYY-MM-DD/*.md` (or legacy `*.jsonl`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct CollectedEpisodicEntry {
    entry_id: String,
    provenance: EpisodicProvenance,
    observed_date: String,
    scope: String,
    project_key: Option<String>,
    thread_id: Option<String>,
    bullets: Vec<String>,
}

#[derive(Debug, Clone)]
struct TopicClaim {
    key: String,
    observed: String,
    provenance: String,
    text: String,
    raw_comment: Option<String>,
    raw_bullet: Option<String>,
}

#[derive(Debug, Default)]
struct ParsedTopicSections {
    frontmatter: Vec<String>,
    preamble: Vec<String>,
    current_items: Vec<CurrentItem>,
    current_claims: Vec<TopicClaim>,
    extra_sections: Vec<Vec<String>>,
    history_lines: Vec<String>,
}

/// Appends deduplicated `src:user` claims to an L1 file (`USER.md` or `MEMORY.md`) under its
/// fixed character budget while preserving EVERY existing non-tombstoned hand-written line
/// (headings, prose paragraphs, numbered lists, and bullets) in original order.
///
/// If the existing file is already at/over `max_chars` (or no new bullet fits without truncating
/// existing content), leaves `base_content` completely untouched and returns `budget_full = true`
/// so the caller records `l1_budget_full` instead of deleting user content (Invariant #1 & #2).
fn regenerate_bounded_l1(
    heading: &str,
    base_content: &str,
    new_user_claims: &[(String, String)],
    max_chars: usize,
    tombstones: &[ForgetTombstone],
) -> (String, u32, bool) {
    let mut seen_norms: BTreeSet<String> = BTreeSet::new();
    let mut preserved_lines: Vec<String> = Vec::new();

    // Preserve ALL existing non-tombstoned lines verbatim (headings, prose, numbered lists,
    // bullets, blank spacing) in original order.
    for raw in base_content.lines() {
        let trimmed = raw.trim();
        if !trimmed.is_empty()
            && tombstones
                .iter()
                .any(|t| t.matches_item(None, None, None, trimmed))
        {
            continue;
        }
        if is_bullet_line(raw) {
            let body = strip_bullet_prefix(trimmed);
            let norm = normalize_for_dedup(body);
            if !norm.is_empty() {
                seen_norms.insert(norm);
            }
        } else if !trimmed.is_empty() {
            let norm = normalize_for_dedup(trimmed);
            if !norm.is_empty() {
                seen_norms.insert(norm);
            }
        }
        preserved_lines.push(raw.to_owned());
    }

    // Collect deduplicated, clean new `src:user` bullets (excluding run-log / "UPDATE supersedes..." noise).
    let mut new_bullets: Vec<String> = Vec::new();
    for (observed, claim) in new_user_claims {
        let clean = neutralize_memory_tags(claim.trim());
        if clean.is_empty() || scan_for_secrets_and_pii(&clean).is_err() {
            continue;
        }
        let lower = clean.to_lowercase();
        if lower.contains("update supersedes") || lower.starts_with("dream run ") {
            continue;
        }
        if tombstones
            .iter()
            .any(|t| t.matches_item(None, None, None, &clean))
        {
            continue;
        }
        let norm = normalize_for_dedup(&clean);
        if norm.is_empty() || !seen_norms.insert(norm) {
            continue;
        }
        let formatted = if observed.is_empty() {
            format!("- {clean}")
        } else {
            format!("- [{observed}] {clean}")
        };
        new_bullets.push(formatted);
    }

    if new_bullets.is_empty() {
        return (base_content.to_owned(), 0, false);
    }

    // Start from exact preserved content (or heading for a brand-new L1 file).
    let mut out = if preserved_lines.is_empty() {
        format!("{heading}\n\n")
    } else {
        let mut s = preserved_lines.join("\n");
        if !s.ends_with('\n') {
            s.push('\n');
        }
        s
    };

    // If existing hand-written file is already at or over budget, NEVER truncate it: skip update
    // and report `l1_budget_full`.
    if out.chars().count() >= max_chars || out.len() >= 8 * 1024 {
        return (base_content.to_owned(), 0, true);
    }

    let mut added: u32 = 0;
    let mut budget_full = false;
    for bullet in new_bullets {
        let candidate_chars = out.chars().count() + bullet.chars().count() + 1;
        let candidate_bytes = out.len() + bullet.len() + 1;
        if candidate_chars > max_chars || candidate_bytes > 8 * 1024 {
            budget_full = true;
            break;
        }
        out.push_str(&bullet);
        out.push('\n');
        added = added.saturating_add(1);
    }

    if added == 0 {
        return (base_content.to_owned(), 0, budget_full);
    }
    (out, added, budget_full)
}

/// Builds a concise unified diff between `before` and `after` (ignoring `updated:` frontmatter churn).
pub(crate) fn build_simple_unified_diff(path: &str, before: &str, after: &str) -> String {
    let old_lines: Vec<&str> = before
        .lines()
        .filter(|l| !l.trim_start().starts_with("updated:"))
        .collect();
    let new_lines: Vec<&str> = after
        .lines()
        .filter(|l| !l.trim_start().starts_with("updated:"))
        .collect();
    if old_lines == new_lines {
        return String::new();
    }
    let old_set: BTreeSet<&str> = old_lines.iter().copied().collect();
    let new_set: BTreeSet<&str> = new_lines.iter().copied().collect();
    let mut diff = format!("--- a/{path}\n+++ b/{path}\n");
    for line in &old_lines {
        if !new_set.contains(line) {
            diff.push('-');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    for line in &new_lines {
        if !old_set.contains(line) {
            diff.push('+');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    diff
}

fn sha256_str_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    let digest = h.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn atomic_write_bytes_no_symlinks(abs: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    if let Ok(meta) = fs::symlink_metadata(abs)
        && meta.file_type().is_symlink()
    {
        return Err(MemoryError::SymlinkRefused {
            path: abs.display().to_string(),
        });
    }
    let parent = abs.parent().ok_or_else(|| MemoryError::InvalidPath {
        path: abs.display().to_string(),
        reason: "missing parent directory".to_owned(),
    })?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".tmp.{}", Uuid::new_v4().simple()));
    let res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, abs)?;
        if let Ok(dir_handle) = File::open(parent) {
            let _ = dir_handle.sync_all();
        }
        Ok(())
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        return Err(MemoryError::Io(err));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Unit & async tests
// ---------------------------------------------------------------------------

/// Write options for transactional dream commits: pin pre/after images for revert and leave the
/// run record to the single `Dreaming` run the service appends for the whole commit.
fn dream_commit_write_options() -> WriteV2Options {
    WriteV2Options {
        pin_preimage: true,
        run_kind: MemoryHistoryRunKind::Dreaming,
        record_run: false,
        ..WriteV2Options::default()
    }
}

#[cfg(test)]
mod tests;
