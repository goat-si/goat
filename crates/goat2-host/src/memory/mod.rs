//! Host integration for GOAT 2's markdown-first memory store and Pen 2 multi-device sync.
//!
//! - [`service`]: Owns the thread-safe [`goat2_memory::MemoryStore`] wrapper, `spawn_blocking`
//!   dispatch, 500ms-debounced `HostFrame::MemoryStatus` watch broadcaster, and periodic/post-ACK
//!   journal GC.
//! - [`access`]: Server-side [`LaunchMemoryCeiling`] and thread-scope enforcement (never trusts
//!   tool arguments for caller privileges).
//! - [`context`]: Session-start `<goat_memory>` L1 prompt block builder.
//! - [`mcp`]: Handlers for the 7 `memory.*` MCP tools and error mapping.
//! - [`commands`]: Handlers for the 9 UI WebSocket memory commands and `subscribe_memory` feed.
//! - [`peer`]: Authenticated Pen 2 `/mesh/memory` server-side WebSocket stream handler.
//! - [`links`]: Outbound Pen 2 `/mesh/memory` peer sync coordinator wired into `pen_links`.

pub mod access;
pub mod commands;
pub mod context;
pub mod links;
pub mod mcp;
pub mod peer;
pub mod service;

pub use access::{LaunchMemoryCeiling, MemoryAccessError, MemoryOperation, authorize_caller};
pub use service::MemoryService;
