use super::*;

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
        conn.pragma_update(None, "journal_size_limit", 64 * 1024 * 1024_i64)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "mmap_size", 0)?;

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

    pub(super) fn persist_hlc(&self) -> Result<(), MemoryError> {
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
        self.conn
            .prepare_cached(
                "INSERT INTO sync_version_vector (origin, max_seq) VALUES (?1, ?2)
                 ON CONFLICT(origin) DO UPDATE SET max_seq = MAX(max_seq, excluded.max_seq)",
            )?
            .execute(params![origin, seq as i64])?;
        Ok(())
    }

    pub fn advance_floor_vector(&self, origin: &str, floor_seq: u64) -> Result<(), MemoryError> {
        self.conn
            .prepare_cached(
                "INSERT INTO sync_floor_vector (origin, floor_seq) VALUES (?1, ?2)
                 ON CONFLICT(origin) DO UPDATE SET floor_seq = MAX(floor_seq, excluded.floor_seq)",
            )?
            .execute(params![origin, floor_seq as i64])?;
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
            .prepare_cached(
                "SELECT path, hlc_ms, hlc_c, origin, content_sha256, deleted
                 FROM sync_lww WHERE path = ?1",
            )?
            .query_row(params![path], |r| {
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
            })
            .optional()?;
        Ok(row)
    }

    pub fn set_lww(&self, record: &LwwRecord) -> Result<(), MemoryError> {
        self.conn
            .prepare_cached(
                "INSERT INTO sync_lww (path, hlc_ms, hlc_c, origin, content_sha256, deleted)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(path) DO UPDATE SET
                   hlc_ms = excluded.hlc_ms,
                   hlc_c = excluded.hlc_c,
                   origin = excluded.origin,
                   content_sha256 = excluded.content_sha256,
                   deleted = excluded.deleted",
            )?
            .execute(params![
                record.path,
                record.hlc.ms as i64,
                record.hlc.c as i64,
                record.origin,
                record.content_sha256,
                if record.deleted { 1i64 } else { 0i64 },
            ])?;
        Ok(())
    }

    pub fn delete_lww(&self, path: &str) -> Result<(), MemoryError> {
        self.conn
            .prepare_cached("DELETE FROM sync_lww WHERE path = ?1")?
            .execute(params![path])?;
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
    // discipline-allow: suppression-reason moved unchanged from sync_db.rs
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

    pub(super) fn insert_sync_op(&self, op: &MemorySyncOp, now_ms: u64) -> Result<(), MemoryError> {
        let forget_json = op
            .forget_target
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let byte_size = estimate_op_bytes(op) as i64;
        self.conn
            .prepare_cached(
                "INSERT OR IGNORE INTO sync_ops
                 (origin, seq, op_id, hlc_ms, hlc_c, path, kind, content_sha256, body, forget_target_json, base_hlc_ms, base_hlc_c, base_origin, byte_size, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?
            .execute(params![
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
}
