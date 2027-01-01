//! Pen 2 multi-device memory sync database (`.sync/sync.sqlite`).
//!
//! Stores replication journal ops (`sync_ops`), bounded out-of-order inbox (`sync_inbox`),
//! known peer ACK watermarks (`sync_peers`), causal version & floor vectors, and LWW state.
//!
//! Zero Outbox Bloat invariants:
//! - `PRAGMA auto_vacuum = INCREMENTAL;` enabled at DB creation.
//! - Immediate ACK GC on every `record_peer_ack` + `PRAGMA incremental_vacuum(512)`.
//! - Hard journal cap (32 MiB, target 16 MiB) NEVER blocks local writes: evicts oldest
//!   non-forget ops in 512-row batches, advances `floor_vector`, sets `snapshot_needed = true`,
//!   and runs `PRAGMA incremental_vacuum(512)`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::limits::{
    MEMORY_SYNC_GC_BATCH_ROWS, MEMORY_SYNC_INBOX_MAX_BYTES, MEMORY_SYNC_INBOX_MAX_OPS,
    MEMORY_SYNC_INBOX_MAX_PER_ORIGIN, MEMORY_SYNC_INBOX_TTL_SECS, MEMORY_SYNC_JOURNAL_HARD_BYTES,
    MEMORY_SYNC_JOURNAL_TARGET_BYTES, MEMORY_SYNC_PEER_LIVE_WINDOW_SECS, MEMORY_SYNC_VACUUM_PAGES,
};
use goat2_contracts::{
    MemoryForgetTarget, MemoryHlc, MemoryOpKind, MemorySyncOp, MemorySyncPeerState,
    MemorySyncPeerStatus, MemorySyncStatusSnapshot, MemoryVersionVector,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::MemoryError;
use crate::forget::{ForgetTombstone, op_matches_tombstone};
use crate::hlc::HlcClock;
use crate::io::{ensure_dir_no_symlinks, ms_to_rfc3339};
use crate::lww::LwwRecord;
use crate::paths::SYNC_DIR;

mod codec;
mod exchange;
mod maintenance;
mod state;
#[allow(unused_imports, reason = "the parent re-exports what codec defines")]
use codec::*;
#[allow(unused_imports, reason = "the parent re-exports what exchange defines")]
use exchange::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what maintenance defines"
)]
use maintenance::*;
#[allow(unused_imports, reason = "the parent re-exports what state defines")]
use state::*;

#[cfg(test)]
mod tests;

const SYNC_DB_FILE: &str = "sync.sqlite";
const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
pub const SYNC_PROTOCOL_VERSION: u32 = 1;

/// Configurable sync journal & inbox limits (defaults to `goat2_contracts::limits`).
#[derive(Debug, Clone, Copy)]
pub struct SyncLimits {
    pub journal_target_bytes: u64,
    pub journal_hard_bytes: u64,
    pub inbox_max_ops: usize,
    pub inbox_max_bytes: u64,
    pub inbox_max_per_origin: usize,
    pub inbox_ttl_secs: u64,
    pub peer_live_window_secs: u64,
    pub gc_batch_rows: usize,
    pub vacuum_pages: u32,
}

impl Default for SyncLimits {
    fn default() -> Self {
        Self {
            journal_target_bytes: MEMORY_SYNC_JOURNAL_TARGET_BYTES,
            journal_hard_bytes: MEMORY_SYNC_JOURNAL_HARD_BYTES,
            inbox_max_ops: MEMORY_SYNC_INBOX_MAX_OPS,
            inbox_max_bytes: MEMORY_SYNC_INBOX_MAX_BYTES,
            inbox_max_per_origin: MEMORY_SYNC_INBOX_MAX_PER_ORIGIN,
            inbox_ttl_secs: MEMORY_SYNC_INBOX_TTL_SECS,
            peer_live_window_secs: MEMORY_SYNC_PEER_LIVE_WINDOW_SECS,
            gc_batch_rows: MEMORY_SYNC_GC_BATCH_ROWS,
            vacuum_pages: MEMORY_SYNC_VACUUM_PAGES,
        }
    }
}

/// Summary of one GC pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcOutcome {
    pub ack_deleted_ops: u32,
    pub cap_evicted_ops: u32,
    pub inbox_pruned_ops: u32,
    pub reclaimed_bytes: u64,
    pub snapshot_needed: bool,
}

/// Result of attempting to buffer an out-of-order op into `sync_inbox`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxInsertResult {
    Buffered,
    Duplicate,
    DroppedCapExceeded,
}

pub struct SyncDb {
    dir: std::path::PathBuf,
    conn: Connection,
    device_id: String,
    limits: SyncLimits,
    clock: HlcClock,
}
