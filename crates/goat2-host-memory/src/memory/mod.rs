//! The pieces of GOAT 2's markdown-first memory host integration that need no thread host, moved out
//! of `crates/goat2-host/src/memory` (PART_HOT Wave 1c). goat2-host re-exports them at
//! `goat2_host::memory` next to the glue it keeps (service, dream, mcp, commands, context, recall,
//! links, peer).
//!
//! - [`access`]: Server-side [`LaunchMemoryCeiling`] and thread-scope enforcement (never trusts
//!   tool arguments for caller privileges).
//! - [`extract`]: Async post-session structured episodic extractor with secret+PII & tombstone guards.
//! - [`model_manager`]: Resumable SHA-256 verified Bekko `a8m` ONNX downloader & idle auto-unloader.
//! - [`watcher`]: 750ms-debounced recursive filesystem watcher with SHA-256 reconciliation.
//! - [`receipts`]: Structured per-turn memory provenance receipt tracking.
//! - [`bot_notes`]: Unified bot-notes storage with per-bot isolated BM25/FTS5 CJK search index.

pub mod access;
pub mod bot_notes;
pub mod extract;
pub mod model_manager;
pub mod receipts;
pub mod watcher;

pub use access::{LaunchMemoryCeiling, MemoryAccessError, MemoryOperation, authorize_caller};
pub use bot_notes::{BotNotesError, UnifiedBotNotesStore, tokenize_cjk_aware};
pub use extract::{
    EPISODIC_ENTRY_MAX_CHARS, EXTRACTOR_QUEUE_CAPACITY, EpisodicExtractor, EpisodicProvenance,
    ExtractedEpisodicEntry, ExtractionOutcome, TurnDigest, extract_digest_now,
    scan_for_secrets_and_pii,
};
pub use model_manager::{
    BEKKO_DEFAULT_REVISION, BEKKO_ESTIMATED_RAM_BYTES, BEKKO_LICENSE, BEKKO_MODEL_ID,
    BekkoArtifactSpec, BekkoByteSource, BekkoByteStream, BekkoDownloadError, BekkoInstallOutcome,
    BekkoModelManager, BekkoModelManifest, ReqwestBekkoByteSource,
};
pub use receipts::{TurnMemoryReceiptStore, to_turn_memory_envelope};
pub use watcher::{
    ExternalMemoryChange, MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS, MEMORY_WATCHER_DEBOUNCE_MS,
    MemoryFsReconciler, MemoryWatcherConfig, MemoryWatcherHandle, should_ignore_memory_rel_path,
    spawn_memory_watcher,
};
