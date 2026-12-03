//! Host integration for GOAT 2's markdown-first memory store and Pen 2 multi-device sync.
//!
//! `access`, `bot_notes`, `extract`, `model_manager`, `receipts` and `watcher` moved to
//! goat2-host-memory (PART_HOT Wave 1c); `crate::memory::...` keeps resolving through the re-export
//! below. The glue listed here stays in the facade: it reaches `ws::peer`, `pen_links`,
//! `control_plane`, `remote_links` or the memory service that holds them.
//!
//! - [`service`]: Owns the thread-safe [`goat2_memory::MemoryStore`] wrapper, `spawn_blocking`
//!   dispatch, 500ms-debounced `HostFrame::MemoryStatus` watch broadcaster, periodic/post-ACK
//!   journal GC, dreaming engine, turn receipt store, and unified bot-notes index.
//! - [`access`]: Server-side [`LaunchMemoryCeiling`] and thread-scope enforcement (never trusts
//!   tool arguments for caller privileges).
//! - [`context`]: Session-start `<goat_memory>` L1 prompt block builder and receipt hook.
//! - [`mcp`]: Handlers for the 7 `memory.*` MCP tools, receipt capture, and error mapping.
//! - [`commands`]: Handlers for the UI WebSocket memory commands and `subscribe_memory` feed.
//! - [`peer`]: Authenticated Pen 2 `/mesh/memory` server-side WebSocket stream handler.
//! - [`links`]: Outbound Pen 2 `/mesh/memory` peer sync coordinator wired into `pen_links`.
//! - [`extract`]: Async post-session structured episodic extractor with secret+PII & tombstone guards.
//! - [`dream`]: Incremental & Home-leader transactional memory consolidation (dreaming) engine.
//! - [`model_manager`]: Resumable SHA-256 verified Bekko `a8m` ONNX downloader & idle auto-unloader.
//! - [`watcher`]: 750ms-debounced recursive filesystem watcher with SHA-256 reconciliation.
//! - [`receipts`]: Structured per-turn memory provenance receipt tracking.
//! - [`bot_notes`]: Unified bot-notes storage with per-bot isolated BM25/FTS5 CJK search index.

pub use goat2_host_memory::*;

pub mod commands;
pub mod context;
pub mod dream;
pub mod links;
pub mod mcp;
pub mod peer;
pub mod recall;
pub mod service;

pub use dream::{
    CandidateExtractor, CandidateFact, ClaimGateFailure, DeterministicTurnExtractor, DreamConfig,
    DreamCursor, DreamCursorStore, DreamLeaderOracle, DreamLeaderStatus, DreamRecoverySummary,
    DreamRunFileChange, DreamScheduleConfig, DreamSchedulerHandle, DreamStage, DreamThreadInput,
    DreamTurn, DreamTurnRole, DreamTurnSource, DreamWatermarkStore, HostDreamLeaderOracle,
    LocalStandaloneLeaderOracle, MEMORY_BOT_L1_MAX_CHARS, MEMORY_DREAM_INTERVAL_SECS,
    MEMORY_DREAM_MAX_ENTRIES_PER_RUN, MEMORY_DREAM_MIN_SESSIONS, MEMORY_RULES_L1_MAX_CHARS,
    MEMORY_USER_L1_MAX_CHARS, MemoryDreamEngine, PendingL1Approval, TransactionalDreamOptions,
    TransactionalDreamResult, VerificationFailure, prune_expired_episodic, spawn_dream_scheduler,
    spawn_transactional_dream_scheduler, validate_claim_level_diff_gate,
    verify_candidate_against_turns,
};
pub use service::{MemoryService, TombstonePurgeProgress};
