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
    conn: Connection,
    device_id: String,
    limits: SyncLimits,
    clock: HlcClock,
}

impl SyncDb {
    pub fn open(root: &Path, device_id: &str, limits: SyncLimits) -> Result<Self, MemoryError> {
        let dir = ensure_dir_no_symlinks(root, Path::new(SYNC_DIR))?;
        let db_path = dir.join(SYNC_DB_FILE);
        let conn = Connection::open(&db_path)?;
        conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;

        // Must be set before journal_mode=WAL or table creation on a brand-new database;
        // migrate pre-existing databases with a one-time best-effort VACUUM.
        let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
        let auto_vacuum: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
        if auto_vacuum != 2 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
            if page_count > 0 {
                let _ = conn.execute_batch("VACUUM;");
            }
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sync_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS sync_ops (
                origin TEXT NOT NULL,
                seq INTEGER NOT NULL,
                op_id TEXT NOT NULL UNIQUE,
                hlc_ms INTEGER NOT NULL,
                hlc_c INTEGER NOT NULL,
                path TEXT NOT NULL,
                kind TEXT NOT NULL,
                content_sha256 TEXT,
                body TEXT,
                forget_target_json TEXT,
                base_hlc_ms INTEGER,
                base_hlc_c INTEGER,
                base_origin TEXT,
                byte_size INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (origin, seq)
             );
             CREATE INDEX IF NOT EXISTS idx_sync_ops_hlc
               ON sync_ops (hlc_ms ASC, hlc_c ASC, origin ASC, seq ASC);
             CREATE INDEX IF NOT EXISTS idx_sync_ops_path
               ON sync_ops (path);
             CREATE TABLE IF NOT EXISTS sync_inbox (
                origin TEXT NOT NULL,
                seq INTEGER NOT NULL,
                op_id TEXT NOT NULL UNIQUE,
                op_json TEXT NOT NULL,
                byte_size INTEGER NOT NULL,
                received_at_ms INTEGER NOT NULL,
                PRIMARY KEY (origin, seq)
             );
             CREATE INDEX IF NOT EXISTS idx_sync_inbox_received
               ON sync_inbox (received_at_ms ASC);
             CREATE TABLE IF NOT EXISTS sync_peers (
                device_id TEXT PRIMARY KEY,
                node_id TEXT,
                name TEXT,
                state TEXT NOT NULL,
                ack_vector_json TEXT NOT NULL,
                last_seen_at_ms INTEGER NOT NULL,
                last_synced_at_ms INTEGER,
                snapshot_needed INTEGER NOT NULL DEFAULT 0,
                last_error TEXT
             );
             CREATE TABLE IF NOT EXISTS sync_version_vector (
                origin TEXT PRIMARY KEY,
                max_seq INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS sync_floor_vector (
                origin TEXT PRIMARY KEY,
                floor_seq INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS sync_lww (
                path TEXT PRIMARY KEY,
                hlc_ms INTEGER NOT NULL,
                hlc_c INTEGER NOT NULL,
                origin TEXT NOT NULL,
                content_sha256 TEXT NOT NULL,
                deleted INTEGER NOT NULL DEFAULT 0
             );",
        )?;

        set_meta_if_absent(&conn, "device_id", device_id)?;
        set_meta_if_absent(&conn, "local_seq", "0")?;
        set_meta_if_absent(&conn, "hlc_ms", "0")?;
        set_meta_if_absent(&conn, "hlc_c", "0")?;
        set_meta_if_absent(&conn, "snapshot_needed", "0")?;
        set_meta_if_absent(
            &conn,
            "protocol_version",
            &SYNC_PROTOCOL_VERSION.to_string(),
        )?;

        let last_ms = get_meta_u64(&conn, "hlc_ms")?.unwrap_or(0);
        let last_c = get_meta_u64(&conn, "hlc_c")?.unwrap_or(0) as u32;

        Ok(Self {
            conn,
            device_id: device_id.to_owned(),
            limits,
            clock: HlcClock::new(last_ms, last_c),
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn limits(&self) -> SyncLimits {
        self.limits
    }

    pub fn tick_hlc(&mut self, now_ms: u64) -> Result<MemoryHlc, MemoryError> {
        let hlc = self.clock.tick(now_ms);
        self.persist_hlc()?;
        Ok(hlc)
    }

    pub fn observe_hlc(
        &mut self,
        remote: &MemoryHlc,
        now_ms: u64,
    ) -> Result<MemoryHlc, MemoryError> {
        let hlc = self.clock.observe(remote, now_ms);
        self.persist_hlc()?;
        Ok(hlc)
    }

    fn persist_hlc(&self) -> Result<(), MemoryError> {
        let cur = self.clock.current();
        set_meta(&self.conn, "hlc_ms", &cur.ms.to_string())?;
        set_meta(&self.conn, "hlc_c", &cur.c.to_string())?;
        Ok(())
    }

    pub fn local_seq(&self) -> Result<u64, MemoryError> {
        Ok(get_meta_u64(&self.conn, "local_seq")?.unwrap_or(0))
    }

    pub fn snapshot_needed(&self) -> Result<bool, MemoryError> {
        Ok(get_meta(&self.conn, "snapshot_needed")?.as_deref() == Some("1"))
    }

    pub fn set_snapshot_needed(&self, needed: bool) -> Result<(), MemoryError> {
        set_meta(
            &self.conn,
            "snapshot_needed",
            if needed { "1" } else { "0" },
        )
    }

    pub fn version_vector(&self) -> Result<MemoryVersionVector, MemoryError> {
        read_vector(&self.conn, "sync_version_vector", "max_seq")
    }

    pub fn floor_vector(&self) -> Result<MemoryVersionVector, MemoryError> {
        read_vector(&self.conn, "sync_floor_vector", "floor_seq")
    }

    pub fn advance_version_vector(&self, origin: &str, seq: u64) -> Result<(), MemoryError> {
        self.conn.execute(
            "INSERT INTO sync_version_vector (origin, max_seq) VALUES (?1, ?2)
             ON CONFLICT(origin) DO UPDATE SET max_seq = MAX(max_seq, excluded.max_seq)",
            params![origin, seq as i64],
        )?;
        Ok(())
    }

    pub fn advance_floor_vector(&self, origin: &str, floor_seq: u64) -> Result<(), MemoryError> {
        self.conn.execute(
            "INSERT INTO sync_floor_vector (origin, floor_seq) VALUES (?1, ?2)
             ON CONFLICT(origin) DO UPDATE SET floor_seq = MAX(floor_seq, excluded.floor_seq)",
            params![origin, floor_seq as i64],
        )?;
        Ok(())
    }

    /// Merges a snapshot's version vector into both local `version_vector` and `floor_vector`
    /// and clears local `snapshot_needed`.
    pub fn apply_snapshot_vector(&self, vector: &MemoryVersionVector) -> Result<(), MemoryError> {
        let tx = self.conn.unchecked_transaction()?;
        for (origin, &seq) in &vector.entries {
            tx.execute(
                "INSERT INTO sync_version_vector (origin, max_seq) VALUES (?1, ?2)
                 ON CONFLICT(origin) DO UPDATE SET max_seq = MAX(max_seq, excluded.max_seq)",
                params![origin, seq as i64],
            )?;
            if origin != &self.device_id {
                tx.execute(
                    "INSERT INTO sync_floor_vector (origin, floor_seq) VALUES (?1, ?2)
                     ON CONFLICT(origin) DO UPDATE SET floor_seq = MAX(floor_seq, excluded.floor_seq)",
                    params![origin, seq as i64],
                )?;
            }
        }
        // Clear any buffered inbox ops now superseded by the snapshot vector.
        for (origin, &seq) in &vector.entries {
            tx.execute(
                "DELETE FROM sync_inbox WHERE origin = ?1 AND seq <= ?2",
                params![origin, seq as i64],
            )?;
        }
        tx.execute(
            "INSERT INTO sync_meta (key, value) VALUES ('snapshot_needed', '0')
             ON CONFLICT(key) DO UPDATE SET value = '0'",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_lww(&self, path: &str) -> Result<Option<LwwRecord>, MemoryError> {
        let row = self
            .conn
            .query_row(
                "SELECT path, hlc_ms, hlc_c, origin, content_sha256, deleted
                 FROM sync_lww WHERE path = ?1",
                params![path],
                |r| {
                    Ok(LwwRecord {
                        path: r.get(0)?,
                        hlc: MemoryHlc {
                            ms: r.get::<_, i64>(1)? as u64,
                            c: r.get::<_, i64>(2)? as u32,
                        },
                        origin: r.get(3)?,
                        content_sha256: r.get(4)?,
                        deleted: r.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn set_lww(&self, record: &LwwRecord) -> Result<(), MemoryError> {
        self.conn.execute(
            "INSERT INTO sync_lww (path, hlc_ms, hlc_c, origin, content_sha256, deleted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET
               hlc_ms = excluded.hlc_ms,
               hlc_c = excluded.hlc_c,
               origin = excluded.origin,
               content_sha256 = excluded.content_sha256,
               deleted = excluded.deleted",
            params![
                record.path,
                record.hlc.ms as i64,
                record.hlc.c as i64,
                record.origin,
                record.content_sha256,
                if record.deleted { 1i64 } else { 0i64 },
            ],
        )?;
        Ok(())
    }

    pub fn delete_lww(&self, path: &str) -> Result<(), MemoryError> {
        self.conn
            .execute("DELETE FROM sync_lww WHERE path = ?1", params![path])?;
        Ok(())
    }

    pub fn list_lww(&self) -> Result<Vec<LwwRecord>, MemoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT path, hlc_ms, hlc_c, origin, content_sha256, deleted
             FROM sync_lww ORDER BY path ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LwwRecord {
                    path: r.get(0)?,
                    hlc: MemoryHlc {
                        ms: r.get::<_, i64>(1)? as u64,
                        c: r.get::<_, i64>(2)? as u32,
                    },
                    origin: r.get(3)?,
                    content_sha256: r.get(4)?,
                    deleted: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Appends a newly minted local operation to `sync_ops` and immediately enforces journal cap.
    /// NEVER fails due to journal cap (evicts oldest ops and flags `snapshot_needed` instead).
    #[allow(clippy::too_many_arguments)]
    pub fn append_local_op(
        &mut self,
        path: &str,
        kind: MemoryOpKind,
        content_sha256: Option<String>,
        body: Option<String>,
        forget_target: Option<MemoryForgetTarget>,
        base: Option<(MemoryHlc, String)>,
        now_ms: u64,
    ) -> Result<MemorySyncOp, MemoryError> {
        let hlc = self.tick_hlc(now_ms)?;
        let seq = self.local_seq()?.saturating_add(1);
        let op_id = format!("{}:{seq}", self.device_id);
        let (base_hlc, base_origin) = match base {
            Some((h, o)) => (Some(h), Some(o)),
            None => (None, None),
        };
        let op = MemorySyncOp {
            op_id,
            origin: self.device_id.clone(),
            seq,
            hlc,
            path: path.to_owned(),
            kind,
            content_sha256,
            body,
            forget_target,
            base_hlc,
            base_origin,
        };

        self.insert_sync_op(&op, now_ms)?;
        set_meta(&self.conn, "local_seq", &seq.to_string())?;
        self.advance_version_vector(&self.device_id, seq)?;

        // Anti-deadlock journal cap enforcement: NEVER blocks local write!
        let _ = self.enforce_journal_cap(now_ms)?;
        Ok(op)
    }

    /// Stores a remote third-party operation into `sync_ops` for store-and-forward relay to other peers.
    pub fn store_relay_op(&mut self, op: &MemorySyncOp, now_ms: u64) -> Result<(), MemoryError> {
        self.insert_sync_op(op, now_ms)?;
        let _ = self.enforce_journal_cap(now_ms)?;
        Ok(())
    }

    fn insert_sync_op(&self, op: &MemorySyncOp, now_ms: u64) -> Result<(), MemoryError> {
        let forget_json = op
            .forget_target
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let byte_size = estimate_op_bytes(op) as i64;
        self.conn.execute(
            "INSERT OR IGNORE INTO sync_ops
             (origin, seq, op_id, hlc_ms, hlc_c, path, kind, content_sha256, body, forget_target_json, base_hlc_ms, base_hlc_c, base_origin, byte_size, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                op.origin,
                op.seq as i64,
                op.op_id,
                op.hlc.ms as i64,
                op.hlc.c as i64,
                op.path,
                op_kind_to_str(op.kind),
                op.content_sha256,
                op.body,
                forget_json,
                op.base_hlc.map(|h| h.ms as i64),
                op.base_hlc.map(|h| h.c as i64),
                op.base_origin,
                byte_size,
                now_ms as i64,
            ],
        )?;
        Ok(())
    }

    /// Returns journal operations strictly newer than `peer_vector`, bounded by `max_ops` and `max_bytes`.
    /// Also returns `has_more`. Filters out any unsynced private paths as defense-in-depth.
    pub fn ops_since(
        &self,
        peer_vector: &MemoryVersionVector,
        max_ops: usize,
        max_bytes: usize,
    ) -> Result<(Vec<MemorySyncOp>, bool), MemoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT origin, seq, op_id, hlc_ms, hlc_c, path, kind, content_sha256, body, forget_target_json, base_hlc_ms, base_hlc_c, base_origin, byte_size
             FROM sync_ops
             ORDER BY hlc_ms ASC, hlc_c ASC, origin ASC, seq ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        let mut used_bytes: usize = 0;
        let mut has_more = false;

        while let Some(r) = rows.next()? {
            let origin: String = r.get(0)?;
            let seq = r.get::<_, i64>(1)? as u64;
            if seq <= peer_vector.get(&origin) {
                continue;
            }
            let path: String = r.get(5)?;
            let kind = str_to_op_kind(&r.get::<_, String>(6)?);
            let forget_json: Option<String> = r.get(9)?;
            let forget_target: Option<MemoryForgetTarget> = forget_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;

            // Defense-in-depth: never leak unsynced private paths (`threads/*`, `projects/local-*`)
            // over the mesh even if an older op row exists in the journal.
            if !is_sync_safe_op(&path, kind, forget_target.as_ref()) {
                continue;
            }

            let byte_size = r.get::<_, i64>(13)?.max(0) as usize;
            if !out.is_empty()
                && (out.len() >= max_ops || used_bytes.saturating_add(byte_size) > max_bytes)
            {
                has_more = true;
                break;
            }
            let base_hlc_ms: Option<i64> = r.get(10)?;
            let base_hlc_c: Option<i64> = r.get(11)?;
            let base_hlc = match (base_hlc_ms, base_hlc_c) {
                (Some(ms), Some(c)) => Some(MemoryHlc {
                    ms: ms as u64,
                    c: c as u32,
                }),
                _ => None,
            };
            let base_origin: Option<String> = r.get(12)?;
            let op = MemorySyncOp {
                op_id: r.get(2)?,
                origin,
                seq,
                hlc: MemoryHlc {
                    ms: r.get::<_, i64>(3)? as u64,
                    c: r.get::<_, i64>(4)? as u32,
                },
                path,
                kind,
                content_sha256: r.get(7)?,
                body: r.get(8)?,
                forget_target,
                base_hlc,
                base_origin,
            };
            used_bytes = used_bytes.saturating_add(byte_size);
            out.push(op);
        }

        Ok((out, has_more))
    }

    /// Inserts an out-of-order op into `sync_inbox` enforcing TTL, per-origin cap, total op cap, and byte cap.
    pub fn buffer_inbox_op(
        &self,
        op: &MemorySyncOp,
        now_ms: u64,
    ) -> Result<InboxInsertResult, MemoryError> {
        let _ = self.prune_expired_inbox(now_ms)?;

        let exists: bool = self
            .conn
            .query_row(
                "SELECT 1 FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
                params![op.origin, op.seq as i64],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if exists {
            return Ok(InboxInsertResult::Duplicate);
        }

        let op_json = serde_json::to_string(op)?;
        let op_bytes = op_json.len() as u64;

        let origin_count: usize = self.conn.query_row(
            "SELECT COUNT(*) FROM sync_inbox WHERE origin = ?1",
            params![op.origin],
            |r| r.get::<_, i64>(0),
        )? as usize;

        let (total_ops, total_bytes) = self.inbox_stats()?;

        if origin_count >= self.limits.inbox_max_per_origin
            || total_ops as usize >= self.limits.inbox_max_ops
            || total_bytes.saturating_add(op_bytes) > self.limits.inbox_max_bytes
        {
            self.set_snapshot_needed(true)?;
            return Ok(InboxInsertResult::DroppedCapExceeded);
        }

        self.conn.execute(
            "INSERT OR IGNORE INTO sync_inbox (origin, seq, op_id, op_json, byte_size, received_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                op.origin,
                op.seq as i64,
                op.op_id,
                op_json,
                op_bytes as i64,
                now_ms as i64,
            ],
        )?;
        Ok(InboxInsertResult::Buffered)
    }

    /// Pops the next contiguous inbox op (`seq == expected_seq`) for `origin` if buffered.
    pub fn pop_ready_inbox_op(
        &self,
        origin: &str,
        expected_seq: u64,
    ) -> Result<Option<MemorySyncOp>, MemoryError> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT op_json FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
                params![origin, expected_seq as i64],
                |r| r.get(0),
            )
            .optional()?;
        let Some(op_json) = json else {
            return Ok(None);
        };
        self.conn.execute(
            "DELETE FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
            params![origin, expected_seq as i64],
        )?;
        let op: MemorySyncOp = serde_json::from_str(&op_json)?;
        Ok(Some(op))
    }

    /// Prunes inbox ops older than `inbox_ttl_secs`. Returns `(pruned_ops, reclaimed_bytes)`.
    pub fn prune_expired_inbox(&self, now_ms: u64) -> Result<(u32, u64), MemoryError> {
        let ttl_ms = self.limits.inbox_ttl_secs.saturating_mul(1000);
        let cutoff = now_ms.saturating_sub(ttl_ms);
        let (count, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM sync_inbox WHERE received_at_ms < ?1",
            params![cutoff as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count > 0 {
            self.conn.execute(
                "DELETE FROM sync_inbox WHERE received_at_ms < ?1",
                params![cutoff as i64],
            )?;
        }
        Ok((count as u32, bytes.max(0) as u64))
    }

    /// Truncates the write-ahead log after a forget, or says why it could not.
    pub fn purge_wal(&self) -> Result<(), MemoryError> {
        crate::index::truncate_wal_checked(&self.conn, SYNC_DB_FILE)
    }

    /// Whether any buffered inbox op is older than the inbox TTL at now_ms.
    pub fn has_expired_inbox(&self, now_ms: u64) -> Result<bool, MemoryError> {
        let cutoff = now_ms.saturating_sub(self.limits.inbox_ttl_secs.saturating_mul(1000));
        let expired: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_inbox WHERE received_at_ms < ?1)",
            params![cutoff as i64],
            |r| r.get(0),
        )?;
        Ok(expired)
    }

    /// Rows inserted, updated or deleted through this (the database's only) connection since it
    /// opened; unchanged means the journal, inbox, peers and vectors are unchanged.
    pub fn total_changes(&self) -> u64 {
        self.conn.total_changes()
    }

    /// Records a peer's ACK version vector and IMMEDIATELY runs `gc_acked_ops` + incremental vacuum.
    pub fn record_peer_ack(
        &mut self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        vector: &MemoryVersionVector,
        now_ms: u64,
    ) -> Result<GcOutcome, MemoryError> {
        let floor = self.floor_vector()?;
        let peer_behind_floor = vector.is_behind(&floor);
        let local_vec = self.version_vector()?;
        let caught_up = !peer_behind_floor
            && local_vec
                .entries
                .iter()
                .all(|(orig, &seq)| vector.get(orig) >= seq);
        let state_str = if peer_behind_floor {
            "snapshot_required"
        } else if caught_up {
            "caught_up"
        } else {
            "syncing"
        };

        let ack_json = serde_json::to_string(vector)?;
        self.conn.execute(
            "INSERT INTO sync_peers
             (device_id, node_id, name, state, ack_vector_json, last_seen_at_ms, last_synced_at_ms, snapshot_needed, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)
             ON CONFLICT(device_id) DO UPDATE SET
               node_id = COALESCE(excluded.node_id, sync_peers.node_id),
               name = COALESCE(excluded.name, sync_peers.name),
               state = excluded.state,
               ack_vector_json = excluded.ack_vector_json,
               last_seen_at_ms = excluded.last_seen_at_ms,
               last_synced_at_ms = excluded.last_synced_at_ms,
               snapshot_needed = excluded.snapshot_needed,
               last_error = NULL",
            params![
                peer_device_id,
                node_id,
                name,
                state_str,
                ack_json,
                now_ms as i64,
                now_ms as i64,
                if peer_behind_floor { 1i64 } else { 0i64 },
            ],
        )?;

        let mut outcome = self.gc_acked_ops(now_ms)?;
        let cap = self.enforce_journal_cap(now_ms)?;
        outcome.cap_evicted_ops = outcome.cap_evicted_ops.saturating_add(cap.cap_evicted_ops);
        outcome.reclaimed_bytes = outcome.reclaimed_bytes.saturating_add(cap.reclaimed_bytes);
        outcome.snapshot_needed = self.snapshot_needed()? || peer_behind_floor;
        Ok(outcome)
    }

    /// Registers or refreshes a peer's presence/state without advancing its ACK vector.
    pub fn upsert_peer_status(
        &self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        state: MemorySyncPeerState,
        now_ms: u64,
        last_error: Option<&str>,
    ) -> Result<(), MemoryError> {
        let empty_vec = serde_json::to_string(&MemoryVersionVector::default())?;
        self.conn.execute(
            "INSERT INTO sync_peers
             (device_id, node_id, name, state, ack_vector_json, last_seen_at_ms, last_synced_at_ms, snapshot_needed, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, 0, ?7)
             ON CONFLICT(device_id) DO UPDATE SET
               node_id = COALESCE(excluded.node_id, sync_peers.node_id),
               name = COALESCE(excluded.name, sync_peers.name),
               state = excluded.state,
               last_seen_at_ms = excluded.last_seen_at_ms,
               last_error = excluded.last_error",
            params![
                peer_device_id,
                node_id,
                name,
                peer_state_to_str(state),
                empty_vec,
                now_ms as i64,
                last_error,
            ],
        )?;
        Ok(())
    }

    /// Immediately deletes every `sync_ops` row ACKed by ALL live peers (seen within `peer_live_window_secs`)
    /// and runs `PRAGMA incremental_vacuum(vacuum_pages)`.
    pub fn gc_acked_ops(&self, now_ms: u64) -> Result<GcOutcome, MemoryError> {
        let mut outcome = GcOutcome::default();
        let live_window_ms = self.limits.peer_live_window_secs.saturating_mul(1000);
        let live_cutoff = now_ms.saturating_sub(live_window_ms);

        // Only peers that have completed at least one ACK participate in GC so a peer stuck in
        // `Connecting` with an empty ACK vector can never permanently pin the journal.
        let mut stmt = self.conn.prepare(
            "SELECT device_id, ack_vector_json FROM sync_peers
             WHERE last_seen_at_ms >= ?1 AND last_synced_at_ms IS NOT NULL",
        )?;
        let live_peers: Vec<(String, MemoryVersionVector)> = stmt
            .query_map(params![live_cutoff as i64], |r| {
                let id: String = r.get(0)?;
                let json: String = r.get(1)?;
                let vec = serde_json::from_str::<MemoryVersionVector>(&json).unwrap_or_default();
                Ok((id, vec))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if live_peers.is_empty() {
            return Ok(outcome);
        }

        // Collect every origin currently present in `sync_ops`.
        let mut orig_stmt = self.conn.prepare("SELECT DISTINCT origin FROM sync_ops")?;
        let origins: Vec<String> = orig_stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut min_acked: BTreeMap<String, u64> = BTreeMap::new();
        for origin in origins {
            let mut min_seq = u64::MAX;
            for (_, pvec) in &live_peers {
                min_seq = min_seq.min(pvec.get(&origin));
            }
            if min_seq > 0 && min_seq != u64::MAX {
                min_acked.insert(origin, min_seq);
            }
        }

        for (origin, ack_seq) in min_acked {
            let (cnt, bytes, max_deleted_seq): (i64, i64, Option<i64>) = self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(byte_size), 0), MAX(seq)
                 FROM sync_ops WHERE origin = ?1 AND seq <= ?2",
                params![origin, ack_seq as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            if cnt > 0 {
                self.conn.execute(
                    "DELETE FROM sync_ops WHERE origin = ?1 AND seq <= ?2",
                    params![origin, ack_seq as i64],
                )?;
                if let Some(max_seq) = max_deleted_seq
                    && max_seq > 0
                {
                    self.advance_floor_vector(&origin, max_seq as u64)?;
                }
                outcome.ack_deleted_ops = outcome.ack_deleted_ops.saturating_add(cnt as u32);
                outcome.reclaimed_bytes =
                    outcome.reclaimed_bytes.saturating_add(bytes.max(0) as u64);
            }
        }

        if outcome.ack_deleted_ops > 0 {
            self.run_incremental_vacuum()?;
        }
        outcome.snapshot_needed = self.snapshot_needed()?;
        Ok(outcome)
    }

    /// Anti-deadlock journal cap enforcement.
    /// When `sync_ops` exceeds `journal_hard_bytes`, deletes oldest non-`Forget` ops in
    /// `gc_batch_rows` (512) batches down to `<= journal_target_bytes`, advances `floor_vector`,
    /// sets `snapshot_needed = true`, marks lagging peers as `SnapshotRequired`, and runs
    /// `PRAGMA incremental_vacuum(512)`. NEVER blocks local writes.
    pub fn enforce_journal_cap(&self, now_ms: u64) -> Result<GcOutcome, MemoryError> {
        let mut outcome = GcOutcome::default();
        let (_, mut journal_bytes) = self.journal_stats()?;
        if journal_bytes <= self.limits.journal_hard_bytes {
            outcome.snapshot_needed = self.snapshot_needed()?;
            return Ok(outcome);
        }

        // First reclaim anything already ACKed by all live peers.
        let ack_gc = self.gc_acked_ops(now_ms)?;
        outcome.ack_deleted_ops = ack_gc.ack_deleted_ops;
        outcome.reclaimed_bytes = ack_gc.reclaimed_bytes;

        (_, journal_bytes) = self.journal_stats()?;
        if journal_bytes <= self.limits.journal_hard_bytes {
            outcome.snapshot_needed = self.snapshot_needed()?;
            return Ok(outcome);
        }

        let mut evicted_any = false;
        let batch_limit = self.limits.gc_batch_rows.max(1) as i64;

        // Evict oldest non-forget ops first down to target_bytes.
        while journal_bytes > self.limits.journal_target_bytes {
            let batch: Vec<(String, u64, u64)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT origin, seq, byte_size FROM sync_ops
                     WHERE kind != 'forget'
                     ORDER BY hlc_ms ASC, hlc_c ASC, origin ASC, seq ASC
                     LIMIT ?1",
                )?;

                stmt.query_map(params![batch_limit], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)?.max(0) as u64,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
            };

            let batch = if !batch.is_empty() {
                batch
            } else if journal_bytes > self.limits.journal_hard_bytes {
                // Only forget ops remain and we are STILL over hard cap: evict oldest so writes never block.
                let mut stmt = self.conn.prepare(
                    "SELECT origin, seq, byte_size FROM sync_ops
                     ORDER BY hlc_ms ASC, hlc_c ASC, origin ASC, seq ASC
                     LIMIT ?1",
                )?;

                stmt.query_map(params![batch_limit], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)?.max(0) as u64,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
            } else {
                break;
            };

            if batch.is_empty() {
                break;
            }

            let tx = self.conn.unchecked_transaction()?;
            for (origin, seq, bsize) in &batch {
                tx.execute(
                    "DELETE FROM sync_ops WHERE origin = ?1 AND seq = ?2",
                    params![origin, *seq as i64],
                )?;
                tx.execute(
                    "INSERT INTO sync_floor_vector (origin, floor_seq) VALUES (?1, ?2)
                     ON CONFLICT(origin) DO UPDATE SET floor_seq = MAX(floor_seq, excluded.floor_seq)",
                    params![origin, *seq as i64],
                )?;
                outcome.cap_evicted_ops = outcome.cap_evicted_ops.saturating_add(1);
                outcome.reclaimed_bytes = outcome.reclaimed_bytes.saturating_add(*bsize);
            }
            tx.commit()?;
            evicted_any = true;
            (_, journal_bytes) = self.journal_stats()?;
        }

        if evicted_any {
            self.set_snapshot_needed(true)?;
            self.mark_lagging_peers_snapshot_required()?;
            self.run_incremental_vacuum()?;
        }

        outcome.snapshot_needed = self.snapshot_needed()?;
        Ok(outcome)
    }

    fn mark_lagging_peers_snapshot_required(&self) -> Result<(), MemoryError> {
        let floor = self.floor_vector()?;
        let mut stmt = self
            .conn
            .prepare("SELECT device_id, ack_vector_json FROM sync_peers")?;
        let peers: Vec<(String, MemoryVersionVector)> = stmt
            .query_map([], |r| {
                let id: String = r.get(0)?;
                let json: String = r.get(1)?;
                let vec = serde_json::from_str(&json).unwrap_or_default();
                Ok((id, vec))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for (device_id, ack_vec) in peers {
            if ack_vec.is_behind(&floor) {
                self.conn.execute(
                    "UPDATE sync_peers SET snapshot_needed = 1, state = 'snapshot_required'
                     WHERE device_id = ?1",
                    params![device_id],
                )?;
            }
        }
        Ok(())
    }

    /// Purges matching unACKed ops in `sync_ops` and `sync_inbox` when `forget` runs.
    /// Never deletes `Forget` ops themselves. Returns total purged count.
    pub fn purge_for_tombstone(&self, tombstone: &ForgetTombstone) -> Result<u32, MemoryError> {
        let mut purged: u32 = 0;

        // 1. Purge matching `sync_ops` (except `forget` ops).
        let to_delete_ops: Vec<(String, i64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT origin, seq, path, body FROM sync_ops WHERE kind != 'forget'")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .filter(|(_, _, path, body)| op_matches_tombstone(path, body.as_deref(), tombstone))
                .map(|(origin, seq, _, _)| (origin, seq))
                .collect()
        };

        let mut purged_sync_ops = false;
        for (origin, seq) in to_delete_ops {
            let n = self.conn.execute(
                "DELETE FROM sync_ops WHERE origin = ?1 AND seq = ?2",
                params![origin, seq],
            )?;
            if n > 0 {
                // Advance the compaction floor past the purged op so a lagging peer that never
                // saw `seq` recovers via a clean post-forget snapshot instead of wedging forever
                // waiting for the permanently purged sequence gap.
                self.advance_floor_vector(&origin, seq.max(0) as u64)?;
                purged_sync_ops = true;
                purged = purged.saturating_add(n as u32);
            }
        }
        if purged_sync_ops {
            self.mark_lagging_peers_snapshot_required()?;
        }

        // 2. Purge matching `sync_inbox` rows.
        let to_delete_inbox: Vec<(String, i64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT origin, seq, op_json FROM sync_inbox")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .filter(|(_, _, op_json)| {
                    serde_json::from_str::<MemorySyncOp>(op_json)
                        .ok()
                        .is_some_and(|op| {
                            op.kind != MemoryOpKind::Forget
                                && op_matches_tombstone(&op.path, op.body.as_deref(), tombstone)
                        })
                })
                .map(|(origin, seq, _)| (origin, seq))
                .collect()
        };

        for (origin, seq) in to_delete_inbox {
            let n = self.conn.execute(
                "DELETE FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
                params![origin, seq],
            )?;
            purged = purged.saturating_add(n as u32);
        }

        if purged > 0 {
            self.run_incremental_vacuum()?;
        }
        Ok(purged)
    }

    pub fn run_incremental_vacuum(&self) -> Result<(), MemoryError> {
        self.run_incremental_vacuum_with_checkpoint(false)
    }

    /// Runs `PRAGMA incremental_vacuum(vacuum_pages)` stepping through all freed-page rows,
    /// followed by a single best-effort non-blocking WAL checkpoint.
    pub fn run_incremental_vacuum_with_checkpoint(
        &self,
        truncate_wal: bool,
    ) -> Result<(), MemoryError> {
        let sql = format!("PRAGMA incremental_vacuum({});", self.limits.vacuum_pages);
        {
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            while rows.next()?.is_some() {}
        }
        self.checkpoint_wal(truncate_wal);
        Ok(())
    }

    /// Best-effort non-blocking WAL checkpoint (`PASSIVE`, plus non-blocking `TRUNCATE` when
    /// requested or idle). Never fails normal reads or writes on `SQLITE_BUSY`.
    pub fn checkpoint_wal(&self, truncate: bool) {
        let passive: rusqlite::Result<(i64, i64, i64)> =
            self.conn
                .query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                });
        let can_truncate = match passive {
            Ok((busy, log, checkpointed)) => {
                truncate || (busy == 0 && log > 0 && checkpointed == log)
            }
            Err(_) => false,
        };
        if can_truncate {
            let _ = self.conn.busy_timeout(Duration::ZERO);
            let _ = self
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                });
            let _ = self
                .conn
                .busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
        }
    }

    pub fn journal_stats(&self) -> Result<(u32, u64), MemoryError> {
        let (cnt, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM sync_ops",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((cnt.max(0) as u32, bytes.max(0) as u64))
    }

    pub fn inbox_stats(&self) -> Result<(u32, u64), MemoryError> {
        let (cnt, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM sync_inbox",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((cnt.max(0) as u32, bytes.max(0) as u64))
    }

    pub fn status_snapshot(
        &self,
        sync_enabled: bool,
    ) -> Result<MemorySyncStatusSnapshot, MemoryError> {
        let local_seq = self.local_seq()?;
        let (journal_ops, journal_bytes) = self.journal_stats()?;
        let (inbox_ops, _) = self.inbox_stats()?;
        let snapshot_needed = self.snapshot_needed()?;
        let floor = self.floor_vector()?;

        let mut stmt = self.conn.prepare(
            "SELECT device_id, node_id, name, state, ack_vector_json, last_seen_at_ms, last_synced_at_ms, snapshot_needed, last_error
             FROM sync_peers ORDER BY device_id ASC",
        )?;
        struct PeerRow {
            device_id: String,
            node_id: Option<String>,
            name: Option<String>,
            state_str: String,
            ack_json: String,
            seen_ms: i64,
            synced_ms: Option<i64>,
            snap_flag: i64,
            last_error: Option<String>,
        }
        let peer_rows: Vec<PeerRow> = stmt
            .query_map([], |r| {
                Ok(PeerRow {
                    device_id: r.get(0)?,
                    node_id: r.get(1)?,
                    name: r.get(2)?,
                    state_str: r.get(3)?,
                    ack_json: r.get(4)?,
                    seen_ms: r.get(5)?,
                    synced_ms: r.get(6)?,
                    snap_flag: r.get(7)?,
                    last_error: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut peers = Vec::with_capacity(peer_rows.len());
        for PeerRow {
            device_id,
            node_id,
            name,
            state_str,
            ack_json,
            seen_ms,
            synced_ms,
            snap_flag,
            last_error,
        } in peer_rows
        {
            let ack_vec =
                serde_json::from_str::<MemoryVersionVector>(&ack_json).unwrap_or_default();
            let peer_snap = snap_flag != 0 || ack_vec.is_behind(&floor);
            let pending_ops = self.count_pending_ops_for(&ack_vec)?;
            let state = if !sync_enabled {
                MemorySyncPeerState::Disabled
            } else if peer_snap {
                MemorySyncPeerState::SnapshotRequired
            } else {
                str_to_peer_state(&state_str)
            };
            peers.push(MemorySyncPeerStatus {
                device_id,
                node_id,
                name,
                state,
                last_seen_at: (seen_ms > 0).then(|| ms_to_rfc3339(seen_ms as u64)),
                last_synced_at: synced_ms.map(|ms| ms_to_rfc3339(ms.max(0) as u64)),
                pending_ops,
                snapshot_needed: peer_snap,
                last_error,
            });
        }

        Ok(MemorySyncStatusSnapshot {
            enabled: sync_enabled,
            protocol_version: SYNC_PROTOCOL_VERSION,
            local_seq,
            journal_ops,
            journal_bytes,
            inbox_ops,
            snapshot_needed,
            peers,
        })
    }

    fn count_pending_ops_for(&self, ack_vec: &MemoryVersionVector) -> Result<u32, MemoryError> {
        let mut stmt = self.conn.prepare("SELECT origin, seq FROM sync_ops")?;
        let mut rows = stmt.query([])?;
        let mut pending: u32 = 0;
        while let Some(r) = rows.next()? {
            let origin: String = r.get(0)?;
            let seq = r.get::<_, i64>(1)? as u64;
            if seq > ack_vec.get(&origin) {
                pending = pending.saturating_add(1);
            }
        }
        Ok(pending)
    }
}

fn estimate_op_bytes(op: &MemorySyncOp) -> usize {
    let base = op.op_id.len() + op.origin.len() + op.path.len() + 64;
    let body = op.body.as_ref().map_or(0, String::len);
    let sha = op.content_sha256.as_ref().map_or(0, String::len);
    let forget = op
        .forget_target
        .as_ref()
        .and_then(|t| serde_json::to_string(t).ok())
        .map_or(0, |s| s.len());
    base + body + sha + forget
}

/// Defense-in-depth check ensuring unsynced private paths (`threads/*`, `projects/local-*`)
/// can never be emitted over the mesh.
fn is_sync_safe_op(
    path: &str,
    kind: MemoryOpKind,
    forget_target: Option<&MemoryForgetTarget>,
) -> bool {
    if kind == MemoryOpKind::Forget {
        if let Some(target) = forget_target
            && let Some(tp) = target.path.as_deref()
            && crate::paths::classify_path(tp).is_ok_and(|info| !info.synced)
        {
            return false;
        }
        return path == crate::paths::FORGOTTEN_PATH
            || crate::paths::classify_path(path).is_ok_and(|info| info.synced);
    }
    crate::paths::classify_path(path).is_ok_and(|info| info.synced)
}

fn read_vector(
    conn: &Connection,
    table: &str,
    col: &str,
) -> Result<MemoryVersionVector, MemoryError> {
    let sql = format!("SELECT origin, {col} FROM {table}");
    let mut stmt = conn.prepare(&sql)?;
    let mut entries = BTreeMap::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let origin: String = r.get(0)?;
        let seq = r.get::<_, i64>(1)?.max(0) as u64;
        entries.insert(origin, seq);
    }
    Ok(MemoryVersionVector { entries })
}

fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>, MemoryError> {
    let val = conn
        .query_row(
            "SELECT value FROM sync_meta WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(val)
}

fn get_meta_u64(conn: &Connection, key: &str) -> Result<Option<u64>, MemoryError> {
    Ok(get_meta(conn, key)?.and_then(|s| s.parse::<u64>().ok()))
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), MemoryError> {
    conn.execute(
        "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

fn set_meta_if_absent(conn: &Connection, key: &str, value: &str) -> Result<(), MemoryError> {
    conn.execute(
        "INSERT OR IGNORE INTO sync_meta (key, value) VALUES (?1, ?2)",
        params![key, value],
    )?;
    Ok(())
}

fn op_kind_to_str(kind: MemoryOpKind) -> &'static str {
    match kind {
        MemoryOpKind::Put => "put",
        MemoryOpKind::AppendEpisodic => "append_episodic",
        MemoryOpKind::Delete => "delete",
        MemoryOpKind::Forget => "forget",
        MemoryOpKind::Conflict => "conflict",
    }
}

fn str_to_op_kind(s: &str) -> MemoryOpKind {
    match s {
        "put" => MemoryOpKind::Put,
        "append_episodic" => MemoryOpKind::AppendEpisodic,
        "delete" => MemoryOpKind::Delete,
        "forget" => MemoryOpKind::Forget,
        "conflict" => MemoryOpKind::Conflict,
        _ => MemoryOpKind::Put,
    }
}

fn peer_state_to_str(state: MemorySyncPeerState) -> &'static str {
    match state {
        MemorySyncPeerState::Idle => "idle",
        MemorySyncPeerState::Connecting => "connecting",
        MemorySyncPeerState::Syncing => "syncing",
        MemorySyncPeerState::CaughtUp => "caught_up",
        MemorySyncPeerState::SnapshotRequired => "snapshot_required",
        MemorySyncPeerState::Error => "error",
        MemorySyncPeerState::Disabled => "disabled",
    }
}

fn str_to_peer_state(s: &str) -> MemorySyncPeerState {
    match s {
        "idle" => MemorySyncPeerState::Idle,
        "connecting" => MemorySyncPeerState::Connecting,
        "syncing" => MemorySyncPeerState::Syncing,
        "caught_up" => MemorySyncPeerState::CaughtUp,
        "snapshot_required" => MemorySyncPeerState::SnapshotRequired,
        "error" => MemorySyncPeerState::Error,
        "disabled" => MemorySyncPeerState::Disabled,
        _ => MemorySyncPeerState::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_db_enables_incremental_auto_vacuum_and_checkpoints_wal() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = SyncDb::open(dir.path(), "dev-a", SyncLimits::default()).unwrap();

        let auto_vacuum: i64 = db
            .conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        let autocheckpoint: i64 = db
            .conn
            .pragma_query_value(None, "wal_autocheckpoint", |r| r.get(0))
            .unwrap();
        assert_eq!(auto_vacuum, 2, "expected auto_vacuum = INCREMENTAL (2)");
        assert_eq!(autocheckpoint, SQLITE_WAL_AUTOCHECKPOINT_PAGES as i64);

        let body = "y".repeat(8192);
        for i in 0..32u64 {
            db.append_local_op(
                &format!("notes/n-{i}.md"),
                MemoryOpKind::Put,
                None,
                Some(body.clone()),
                None,
                None,
                1_700_000_000_000 + i,
            )
            .unwrap();
        }

        // Delete rows to populate freelist pages, then prove one incremental_vacuum call frees > 1 page.
        db.conn.execute("DELETE FROM sync_ops", []).unwrap();
        let freelist_before: i64 = db
            .conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(
            freelist_before > 20,
            "expected > 20 freelist pages before vacuum, got {freelist_before}"
        );

        db.run_incremental_vacuum_with_checkpoint(true).unwrap();

        let freelist_after: i64 = db
            .conn
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .unwrap();
        assert!(
            freelist_before - freelist_after >= 20,
            "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
        );

        let wal_path = dir.path().join(".sync/sync.sqlite-wal");
        if wal_path.exists() {
            assert_eq!(
                std::fs::metadata(&wal_path).unwrap().len(),
                0,
                "expected sync WAL to be truncated to 0 bytes after checkpoint"
            );
        }
    }

    #[test]
    fn gc_acked_ops_never_advances_floor_past_actually_deleted_seq() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = SyncDb::open(dir.path(), "dev-b", SyncLimits::default()).unwrap();

        // Store relay op (dev-a, seq=1) on dev-b.
        let relay_op = MemorySyncOp {
            op_id: "dev-a:1".to_owned(),
            origin: "dev-a".to_owned(),
            seq: 1,
            hlc: MemoryHlc { ms: 1000, c: 0 },
            path: "projects/alpha.md".to_owned(),
            kind: MemoryOpKind::Put,
            content_sha256: None,
            body: Some("# Alpha\n".to_owned()),
            forget_target: None,
            base_hlc: None,
            base_origin: None,
        };
        db.store_relay_op(&relay_op, 1000).unwrap();
        db.advance_version_vector("dev-a", 1).unwrap();

        // Peer dev-a reconnects advertising {dev-a: 5} (ops 2..=5 not yet received by dev-b!).
        let mut peer_vec = MemoryVersionVector::default();
        peer_vec.entries.insert("dev-a".to_owned(), 5);
        let gc = db
            .record_peer_ack("dev-a", None, None, &peer_vec, 2000)
            .unwrap();
        assert_eq!(gc.ack_deleted_ops, 1);

        // Floor MUST be 1 (the max seq actually deleted), NEVER 5!
        assert_eq!(db.floor_vector().unwrap().get("dev-a"), 1);
    }
}
