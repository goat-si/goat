//! GOAT 2's markdown-first memory host integration and Pen 2 multi-device memory sync, moved out of
//! `crates/goat2-host/src/memory` (PART_HOT Wave 1c: access, bot_notes, extract, model_manager,
//! receipts, watcher; Wave 2 W2-memA: service, dream, mcp, commands, context, recall, links, peer).
//! goat2-host re-exports them at `goat2_host::memory` and keeps only the dream leader oracle that
//! reads its control plane and Pen links (`HostDreamLeaderOracle`).
//!
//! - [`service`]: Owns the thread-safe [`goat2_memory::MemoryStore`] wrapper, `spawn_blocking`
//!   dispatch, 500ms-debounced `HostFrame::MemoryStatus` watch broadcaster, periodic/post-ACK
//!   journal GC, dreaming engine, turn receipt store, and unified bot-notes index.
//! - [`access`]: Server-side [`LaunchMemoryCeiling`] and thread-scope enforcement (never trusts
//!   tool arguments for caller privileges).
//! - [`context`]: Session-start `<goat_memory>` L1 prompt block builder and receipt hook.
//! - [`mcp`]: Handlers for the 7 `memory.*` MCP tools, receipt capture, and error mapping.
//! - [`commands`]: Handlers for the UI WebSocket memory commands and `subscribe_memory` feed.
//! - [`recall`]: Per-turn memory recall and its receipt.
//! - [`peer`]: Authenticated Pen 2 `/mesh/memory` server-side WebSocket stream handler.
//! - [`links`]: Outbound Pen 2 `/mesh/memory` peer sync coordinator wired into `pen_links`.
//! - [`extract`]: Async post-session structured episodic extractor with secret+PII & tombstone guards.
//! - [`dream`]: Incremental & Home-leader transactional memory consolidation (dreaming) engine.
//! - [`model_manager`]: Resumable SHA-256 verified Bekko `a8m` ONNX downloader & idle auto-unloader.
//! - [`watcher`]: 750ms-debounced recursive filesystem watcher with SHA-256 reconciliation.
//! - [`receipts`]: Structured per-turn memory provenance receipt tracking.
//! - [`bot_notes`]: Unified bot-notes storage with per-bot isolated BM25/FTS5 CJK search index.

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

/// Installs the host provider/factory lookup bridge into both the Dreaming engine (Tier 1/2/3)
/// and Stage 1 structured LLM episodic extraction.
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
