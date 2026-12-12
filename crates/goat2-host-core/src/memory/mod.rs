//! Host integration for GOAT 2's markdown-first memory store and Pen 2 multi-device sync.
//!
//! `access`, `bot_notes`, `extract`, `model_manager`, `receipts` and `watcher` moved to
//! goat2-host-memory in PART_HOT Wave 1c, and `service`, `dream`, `mcp`, `commands`, `context`,
//! `recall`, `links` and `peer` followed in Wave 2 W2-memA; `crate::memory::...` keeps resolving
//! through the re-export below. The dream leader oracle ([`HostDreamLeaderOracle`]) reads
//! `control_plane` and `pen_links`, so it moved to goat2-host-mesh in Wave 2 W2-mesh; [`dream`] is
//! that crate's `memory::dream`, which re-exports the whole dreaming engine next to the oracle.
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

#[cfg(test)]
pub mod agentic_dream;

pub use goat2_host_memory::*;

pub use goat2_host_mesh::memory::dream;

pub use dream::HostDreamLeaderOracle;
