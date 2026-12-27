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
mod async_now_tests;
#[cfg(test)]
mod drain_race_tests;
#[cfg(test)]
mod family_tests;
#[cfg(test)]
mod fearless_pruning_recovery_tests;
#[cfg(test)]
mod fearless_pruning_tests;
mod page_family;
#[cfg(test)]
mod pressure_tests;
#[cfg(test)]
mod safety_layers_tests;
#[cfg(test)]
mod tier_rank_tests;
mod topic_routing;
#[cfg(test)]
mod utf8_boundary_tests;

use page_family::PageFamily;
use topic_routing::ConceptFactIndex;

mod admission;
pub mod agentic;
pub mod agentic_mcp;
pub mod agentic_telemetry;
pub mod anti_wipeout;
mod apply;
mod bullets;
mod candidates;
mod claim_gate;
pub mod cleanup_migration;
pub mod compaction_sweep;
mod cycle;
mod episodic;
mod l1_plan;
mod maintenance;
mod model_rank;
pub mod model_tier;
mod pressure;
mod recovery;
mod scheduler;
mod sentences;
pub mod staging_overlay;
mod stores;
mod tokens;
mod topics;
mod transaction;
pub mod trust_gate;

pub use admission::DreamAdmission;
pub(crate) use admission::{busy_report, outcome_of, running_report};
pub use agentic::*;
pub use agentic_mcp::*;
pub use agentic_telemetry::*;
pub use anti_wipeout::*;
use apply::*;
use bullets::*;
pub use candidates::*;
pub use claim_gate::*;
pub use cleanup_migration::*;
pub use compaction_sweep::*;
use cycle::*;
pub use episodic::*;
use l1_plan::*;
pub use l1_plan::{USER_L1_DEMOTION_TARGET_CHARS, USER_L1_MAX_CHARS};
use maintenance::*;
pub use model_rank::*;
pub use model_tier::*;
pub use pressure::PressureDreamOutcome;
pub use scheduler::*;
pub use sentences::*;
pub use staging_overlay::*;
pub use stores::*;
use tokens::*;
use topics::*;
pub use trust_gate::*;

const DREAM_ACTOR: &str = "memory-dream";
const WATERMARK_DIR: &str = ".dream";
const WATERMARK_REL_PATH: &str = ".dream/watermarks.json";
const DREAM_CURSOR_REL_PATH: &str = ".dream/cursor.json";
const DREAM_PENDING_L1_REL_PATH: &str = ".dream/pending_l1_approval.json";
const WATERMARK_SCHEMA_VERSION: u32 = 1;
const CURSOR_SCHEMA_VERSION: u32 = 1;
const MAX_CANDIDATE_CHARS: usize = 400;
/// On-disk maintenance threshold for `MEMORY.md`, aligned to its prompt slot budget (`2,500` chars).
pub const L1_MAX_CHARS: usize = MEMORY_RULES_L1_MAX_CHARS;
/// Target size after demoting dream-owned `MEMORY.md` bullets (90% of slot budget).
pub const L1_DEMOTION_TARGET_CHARS: usize = 2_250;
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

/// RAII guard for a slot claimed with [`MemoryDreamEngine::claim_slot`]; dropping it releases the
/// slot ([`MemoryDreamEngine::release_slot`]), also when the run panics.
struct RunningGuard<'a>(&'a MemoryDreamEngine);

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.0.release_slot();
    }
}

/// Bounded, fact-checked memory consolidation (dreaming) engine.
pub struct MemoryDreamEngine {
    memory_root: PathBuf,
    config: DreamConfig,
    extractor: Arc<dyn CandidateExtractor>,
    running: AtomicBool,
    running_tx: watch::Sender<bool>,
    cancel_flag: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
    auto_check: Arc<Notify>,
    stage_tx: watch::Sender<Option<DreamStage>>,
    leader_oracle: Mutex<Arc<dyn DreamLeaderOracle>>,
    provider_pool: Mutex<Arc<dyn DreamProviderPool>>,
    live_egress: Mutex<DreamModelConsentConfig>,
    semantic_consolidator: Mutex<Arc<dyn DreamSemanticConsolidator>>,
    agentic_runner: Mutex<Arc<dyn DreamAgenticRunner>>,
    last_report: Mutex<Option<MemoryDreamReport>>,
    /// Run id of the transactional run holding the slot, joined by a second "Dream now".
    active_run_id: Mutex<Option<String>>,
    /// Recently settled runs, published as `dreamRecentOutcomes`.
    recent_outcomes: Mutex<admission::RecentOutcomes>,
    pending_l1_lock: tokio::sync::Mutex<()>,
    /// Monotonic instant of the last admitted Pressure Dream in this process (wall-clock changes
    /// cannot shorten the spacing while the process lives).
    last_pressure_admit: Mutex<Option<std::time::Instant>>,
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
        let (running_tx, _) = watch::channel(false);
        Self {
            memory_root,
            config,
            extractor,
            running: AtomicBool::new(false),
            running_tx,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            cancel_notify: Arc::new(Notify::new()),
            auto_check: Arc::default(),
            stage_tx,
            leader_oracle: Mutex::new(Arc::new(LocalStandaloneLeaderOracle::new("local"))),
            provider_pool: Mutex::new(Arc::new(EmptyDreamProviderPool)),
            live_egress: Mutex::default(),
            semantic_consolidator: Mutex::new(Arc::new(NoopDreamSemanticConsolidator)),
            agentic_runner: Mutex::new(Arc::new(NoopDreamAgenticRunner)),
            last_report: Mutex::new(None),
            active_run_id: Mutex::new(None),
            recent_outcomes: Mutex::default(),
            pending_l1_lock: tokio::sync::Mutex::new(()),
            last_pressure_admit: Mutex::new(None),
        }
    }

    /// Replaces the provider pool queried during model-unpinned Dreaming resolution.
    pub fn set_provider_pool(&self, pool: Arc<dyn DreamProviderPool>) {
        *self.provider_pool.lock().unwrap_or_else(|p| p.into_inner()) = pool;
    }

    /// Returns the currently configured provider pool.
    pub fn provider_pool(&self) -> Arc<dyn DreamProviderPool> {
        self.provider_pool
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Replaces the sandboxed read-only semantic consolidator invoked for Tier 1 / Tier 2 runs.
    pub fn set_semantic_consolidator(&self, consolidator: Arc<dyn DreamSemanticConsolidator>) {
        *self
            .semantic_consolidator
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = consolidator;
    }

    /// Returns the currently configured semantic consolidator.
    pub fn semantic_consolidator(&self) -> Arc<dyn DreamSemanticConsolidator> {
        self.semantic_consolidator
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Replaces the sandboxed multi-turn Agentic Dreaming runner wired by the host.
    pub fn set_agentic_runner(&self, runner: Arc<dyn DreamAgenticRunner>) {
        *self
            .agentic_runner
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = runner;
    }

    /// Returns the currently configured Agentic Dreaming runner.
    pub fn agentic_runner(&self) -> Arc<dyn DreamAgenticRunner> {
        self.agentic_runner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Resolves the live Dreaming execution mode & model for `cfg` against the current provider
    /// pool, returning `(resolution, mode_label)` where `mode_label` is `"agentic"` or
    /// `"deterministic"`.
    pub fn resolve_effective_model(
        &self,
        cfg: &goat2_contracts::MemoryDreamModelConfig,
    ) -> (DreamModelResolution, &'static str) {
        let policy = DreamModelPolicy::from_contract(cfg);
        if matches!(policy, DreamModelPolicy::DeterministicOnly) {
            return (
                DreamModelResolution {
                    tier: DreamExecutionTier::Tier0Deterministic,
                    fallback_reason: Some("policy_deterministic_only".to_owned()),
                },
                "deterministic",
            );
        }
        let candidates = self.provider_pool().list_candidates();
        let Ok(consent) = self.current_consent() else {
            return (
                DreamModelResolution {
                    tier: DreamExecutionTier::Tier0Deterministic,
                    fallback_reason: Some("memory_policy_unavailable".into()),
                },
                "agentic",
            );
        };
        let policy = if consent.policy == DreamModelPolicy::DeterministicOnly {
            DreamModelPolicy::DeterministicOnly
        } else {
            policy
        };
        let resolution = resolve_agentic_dream_model(&policy, &consent, &candidates);
        let mode = if policy == DreamModelPolicy::DeterministicOnly {
            "deterministic"
        } else {
            "agentic"
        };
        (resolution, mode)
    }

    pub(crate) fn sync_egress(&self, providers: &[String]) -> Result<(), MemoryError> {
        let mut active = self.live_egress.lock().unwrap_or_else(|p| p.into_inner());
        *active = DreamModelConsentConfig::from_providers(providers.iter().cloned());
        self.model_consent_store()
            .set_authorized_providers(providers.iter().cloned())?;
        Ok(())
    }

    pub(crate) fn current_consent(&self) -> Result<DreamModelConsentConfig, MemoryError> {
        let mut consent = self.model_consent_store().load()?;
        consent.restrict_to(&self.live_egress.lock().unwrap_or_else(|p| p.into_inner()));
        Ok(consent)
    }

    /// Returns the persistent fail-closed memory-egress consent & model policy store.
    pub fn model_consent_store(&self) -> DreamModelConsentStore {
        DreamModelConsentStore::new(self.memory_root.clone())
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

    /// Subscribes to dream/recovery running state transitions so waiters wake immediately when
    /// the slot clears without fixed-interval polling.
    pub fn watch_running(&self) -> watch::Receiver<bool> {
        self.running_tx.subscribe()
    }

    /// Requests cancellation of an in-flight dreaming run. Returns `true` if a dream was active.
    pub fn cancel_current_dream(&self) -> bool {
        // Serialized with claim_slot/release_slot: never leaves a stale flag for the next run.
        let _slot = self.active_run_id.lock().unwrap_or_else(|p| p.into_inner());
        if self.running.load(Ordering::SeqCst) {
            self.cancel_flag.store(true, Ordering::SeqCst);
            self.cancel_notify.notify_waiters();
            true
        } else {
            false
        }
    }

    /// Returns the `.dream/cursor.json` sidecar store.
    pub fn cursor_store(&self) -> DreamCursorStore {
        DreamCursorStore::new(self.memory_root.clone())
    }

    pub(crate) fn request_auto_check(&self) {
        self.auto_check.notify_one();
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

    /// Monotonic time since the last Pressure Dream admitted in this process.
    pub(super) fn since_last_pressure_admit(&self) -> Option<Duration> {
        self.last_pressure_admit
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .map(|at| at.elapsed())
    }

    fn mark_pressure_admitted(&self) {
        *self
            .last_pressure_admit
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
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
    /// Optional per-run override of the persistent [`DreamModelPolicy`] (default `None` → uses
    /// `.dream/model_policy.json`, which defaults to `DreamModelPolicy::Auto`).
    pub model_policy: Option<DreamModelPolicy>,
    /// Optional provider options (reasoning effort, speed tier) when running a pinned selection.
    pub pinned_options: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
    /// Zero-LLM Pressure Dream: skips the idle cadence gate (the 1-hour pressure spacing applies
    /// instead), episodic collection and the Tier 1 / Tier 2 semantic pass; runs only Tier 0 L1
    /// dedup and pressure-mode demotion, and leaves the backlog cursor state untouched.
    pub pressure_only: bool,
}

impl Default for TransactionalDreamOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            force: false,
            require_l1_approval: false,
            episodic_retention: MemoryEpisodicRetention::Days90,
            max_entries_per_run: MEMORY_DREAM_MAX_ENTRIES_PER_RUN,
            auto_interval_secs: MEMORY_DREAM_INTERVAL_SECS,
            auto_min_sessions: MEMORY_DREAM_MIN_SESSIONS,
            model_policy: None,
            pinned_options: None,
            pressure_only: false,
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
    /// True when this change atomically retired an emptied redundant `part-<n>.md` page.
    #[serde(default)]
    pub retired: bool,
}

/// Rich outcome of a transactional Memory v2 dream run.
#[derive(Debug, Clone)]
pub struct TransactionalDreamResult {
    pub report: MemoryDreamReport,
    pub dream_epoch: u64,
    pub entries_consumed: usize,
    pub pruned_episodic_shards: u32,
    pub pending_l1_approval: Option<PendingL1Approval>,
    pub pending_l1_approvals: Vec<PendingL1Approval>,
    pub file_changes: Vec<DreamRunFileChange>,
    pub cancelled: bool,
    pub note: Option<String>,
    pub executed_tier: DreamExecutionTier,
    pub executed_mode: String,
    pub resolved_model: Option<String>,
    pub fallback_reason: Option<String>,
    pub agent_turns: Option<u32>,
    pub duration_ms: Option<u64>,
    pub usage_summary: Option<String>,
    pub agentic_telemetry: Option<AgenticRunTelemetry>,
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
    /// Optional staged snapshot of `base_content` so crash recovery can reconstruct exact diffs
    /// even for entries that already landed on disk (`AlreadyWritten`) before the crash.
    #[serde(default)]
    before_rel: Option<String>,
    /// Original revision before the dream run (for crash-durable revertible run records).
    #[serde(default)]
    base_revision: Option<String>,
    base_sha256: String,
    new_sha256: String,
    is_l1: bool,
    /// Main page of the page family; recovery stops a family at its first member it cannot
    /// roll forward (members are staged in dependency order).
    #[serde(default)]
    family: Option<String>,
    #[serde(default)]
    allow_shrink: bool,
    /// L2 target paths whose commit MUST succeed before crash recovery may apply this entry.
    #[serde(default)]
    archive_deps: BTreeSet<String>,
    /// Canonical keys of demoted L1 bullets whose SHA-256-verified archive must exist on disk
    /// before crash recovery may apply an L1 shrink.
    #[serde(default)]
    archived_demoted_keys: BTreeSet<String>,
    /// Non-tombstoned `## History` entries to durably append to `.archive/<path>` under store lock
    /// before mutating or retiring this file (idempotent on recovery replay).
    #[serde(default)]
    archive_entries: Vec<Vec<String>>,
    /// True when this entry retires an emptied redundant `part-<n>.md` page.
    #[serde(default)]
    retire: bool,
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

#[cfg(test)]
mod project_scope_tests;
