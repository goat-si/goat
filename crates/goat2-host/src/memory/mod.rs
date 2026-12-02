//! Host integration for GOAT 2's markdown-first memory store and Pen 2 multi-device sync.
//!
//! - [`service`]: Owns the thread-safe [`goat2_memory::MemoryStore`] wrapper, `spawn_blocking`
//!   dispatch, 500ms-debounced `HostFrame::MemoryStatus` watch broadcaster, periodic/post-ACK
//!   journal GC, dreaming engine, turn receipt store, and unified bot-notes index.
//! - [`access`]: Server-side [`LaunchMemoryCeiling`] and thread-scope enforcement (never trusts
//!   tool arguments for caller privileges).
//! - [`context`]: Session-start `<goat_memory>` L1 prompt block builder and receipt hook.
//! - [`mcp`]: Handlers for the 7 `memory.*` MCP tools, receipt capture, and error mapping.
//! - [`commands`]: Handlers for the 9 UI WebSocket memory commands and `subscribe_memory` feed.
//! - [`peer`]: Authenticated Pen 2 `/mesh/memory` server-side WebSocket stream handler.
//! - [`links`]: Outbound Pen 2 `/mesh/memory` peer sync coordinator wired into `pen_links`.
//! - [`dream`]: Incremental conversation memory consolidation (fact-checked dreaming, conflict
//!   detection, stale-entry decay/deduplication, and background scheduling hook).
//! - [`receipts`]: Structured per-turn memory provenance receipt tracking.
//! - [`bot_notes`]: Unified bot-notes storage with per-bot isolated BM25/FTS5 CJK search index.

pub mod access;
pub mod bot_notes;
pub mod commands;
pub mod context;
pub mod dream;
pub mod links;
pub mod mcp;
pub mod peer;
pub mod recall;
pub mod receipts;
pub mod service;

pub use access::{LaunchMemoryCeiling, MemoryAccessError, MemoryOperation, authorize_caller};
pub use bot_notes::{BotNotesError, UnifiedBotNotesStore, tokenize_cjk_aware};
pub use dream::{
    CandidateExtractor, CandidateFact, DeterministicTurnExtractor, DreamConfig,
    DreamScheduleConfig, DreamSchedulerHandle, DreamThreadInput, DreamTurn, DreamTurnRole,
    DreamTurnSource, DreamWatermarkStore, MemoryDreamEngine, VerificationFailure,
    spawn_dream_scheduler, verify_candidate_against_turns,
};
pub use receipts::{TurnMemoryReceiptStore, to_turn_memory_envelope};
pub use service::MemoryService;
