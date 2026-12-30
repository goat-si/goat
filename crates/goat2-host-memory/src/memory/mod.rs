//! Markdown memory and Pen 2 sync, re-exported as `goat2_host::memory`.
//!
//! [`service`] wraps [`goat2_memory::MemoryStore`] and coordinates blocking work, status
//! updates, journal GC, consolidation and indexing. [`access`] enforces launch and thread
//! limits from host state. [`mcp`] and [`commands`] expose tools and UI commands respectively.
//!
//! [`context`] builds the session prompt. [`recall`] supplies per-turn results and [`receipts`]
//! tracks provenance. [`extract`] produces episodic entries for [`dream`] to consolidate.
//!
//! [`peer`] accepts authenticated `/mesh/memory` streams and [`links`] connects to peers.
//! [`watcher`] reconciles local edits. [`bot_notes`] isolates search indexes by bot and
//! [`model_manager`] manages the verified local embedding model.

pub mod access;
pub mod boilerplate;
pub mod bot_notes;
pub mod commands;
pub mod context;
pub mod dream;
pub mod embed_helper;
pub mod embed_worker;
pub mod extract;
pub mod labels;
pub mod links;
pub mod mcp;
pub mod model_manager;
pub mod peer;
pub mod recall;
pub mod receipts;
pub mod search_embed;
pub mod service;
pub mod sidecar_gc;
pub mod watcher;

pub use access::{
    LaunchMemoryCeiling, MemoryAccessError, MemoryOperation, SessionMemoryPolicy, authorize_caller,
};
pub use bot_notes::{BotNotesError, UnifiedBotNotesStore, tokenize_cjk_aware};
pub use dream::{
    AntiWipeoutConfig, AntiWipeoutFileDelta, AntiWipeoutGuard, AntiWipeoutViolation,
    CandidateExtractor, CandidateFact, ClaimGateFailure, DeterministicTurnExtractor,
    DiskStagingSession, DreamConfig, DreamCursor, DreamCursorStore, DreamLeaderOracle,
    DreamLeaderStatus, DreamRecoverySummary, DreamRunFileChange, DreamScheduleConfig,
    DreamSchedulerHandle, DreamStage, DreamStagingOverlay, DreamThreadInput, DreamTurn,
    DreamTurnRole, DreamTurnSource, DreamWatermarkStore, LocalStandaloneLeaderOracle,
    MEMORY_BOT_L1_MAX_CHARS, MEMORY_DREAM_INTERVAL_SECS, MEMORY_DREAM_MAX_ENTRIES_PER_RUN,
    MEMORY_DREAM_MIN_SESSIONS, MEMORY_RULES_L1_MAX_CHARS, MEMORY_USER_L1_MAX_CHARS,
    MemoryDreamEngine, MemoryTrustGate, PendingL1Approval, TransactionalDreamOptions,
    TransactionalDreamResult, TrustGateMode, TrustGateViolation, VerificationFailure,
    prune_expired_episodic, spawn_dream_scheduler, spawn_transactional_dream_scheduler,
    validate_claim_level_diff_gate, verify_candidate_against_turns,
};
pub use extract::{
    BridgedEpisodicLlmExtractor, EPISODIC_ENTRY_MAX_CHARS, EXTRACTOR_QUEUE_CAPACITY,
    EpisodicExtractor, EpisodicLlmExtractor, EpisodicProvenance, ExtractedEpisodicEntry,
    ExtractionOutcome, STAGE1_WARM_CACHE_MAX_TOKENS, Stage1ExtractContext, Stage1LlmOutput,
    Stage1Route, TurnDigest, extract_digest_now, extract_digest_with_llm_async,
    resolve_stage1_extraction_routes, scan_for_secrets_and_pii, stage1_extraction_output_schema,
};
pub use labels::{MemoryLabelResolver, apply_host_labels};
pub use model_manager::{
    BEKKO_DEFAULT_REVISION, BEKKO_ESTIMATED_RAM_BYTES, BEKKO_LICENSE, BEKKO_MODEL_ID,
    BekkoArtifactSpec, BekkoByteSource, BekkoByteStream, BekkoDownloadError, BekkoInstallOutcome,
    BekkoModelManager, BekkoModelManifest, ReqwestBekkoByteSource,
};
pub use receipts::{TurnMemoryReceiptStore, to_turn_memory_envelope};
pub use service::{MemoryService, TombstonePurgeProgress};
pub use watcher::{
    ExternalMemoryChange, MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS, MEMORY_WATCHER_DEBOUNCE_MS,
    MemoryFsReconciler, MemoryWatcherConfig, MemoryWatcherHandle, should_ignore_memory_rel_path,
    spawn_memory_watcher,
};

/// Shares the host provider lookup between Dreaming and Stage 1 episodic extraction.
pub fn install_memory_llm_bridge<L: dream::DreamFactoryLookup + 'static>(
    service: &MemoryService,
    lookup: std::sync::Arc<L>,
) {
    dream::install_dream_bridge(service.dream_engine(), std::sync::Arc::clone(&lookup));
    if let Some(owner) = service.upgrade_arc() {
        service.set_episodic_llm_extractor(Some(std::sync::Arc::new(
            extract::BridgedEpisodicLlmExtractor::for_service(lookup, &owner),
        )));
    }
}
