use super::*;
use std::{io, path::PathBuf};

fn is_sqlite_corruption(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

fn corrupt_error(msg: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
        Some(msg),
    )
}

const SEQ_FLOOR: &str = "sync.seq_floor";

fn sidecar_path(db_path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    std::path::PathBuf::from(os)
}

fn is_plain_regular_file(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_file() && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_file()
    }
}

fn quarantine_orphan_sidecars(db: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(db) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            quarantine_sqlite(db, false)?;
            Ok(())
        }
        Err(err) => Err(err),
        Ok(meta) if !is_plain_regular_file(&meta) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing non-regular file {}", db.display()),
        )),
        Ok(_) => {
            for suffix in ["-wal", "-shm", "-journal"] {
                let sidecar = sidecar_path(db, suffix);
                match std::fs::symlink_metadata(&sidecar) {
                    Ok(meta) if !is_plain_regular_file(&meta) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("refusing non-regular file {}", sidecar.display()),
                        ));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
            Ok(())
        }
    }
}

fn quarantine_sqlite(db: &Path, corrupt: bool) -> io::Result<PathBuf> {
    let kind = if corrupt { "corrupt" } else { "orphan" };
    let dest = sidecar_path(db, &format!(".{kind}-{}", uuid::Uuid::new_v4().simple()));
    let mut moves = Vec::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let from = sidecar_path(db, suffix);
        let to = sidecar_path(&dest, suffix);
        match std::fs::symlink_metadata(&to) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        }
        match std::fs::symlink_metadata(&from) {
            Ok(meta) if !is_plain_regular_file(&meta) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("refusing non-regular file {}", from.display()),
                ));
            }
            Ok(_) if suffix.is_empty() && !corrupt => {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            Ok(_) => moves.push((from, to)),
            Err(err)
                if err.kind() == io::ErrorKind::NotFound && (!suffix.is_empty() || !corrupt) => {}
            Err(err) => return Err(err),
        }
    }
    if !moves.is_empty() {
        for (from, to) in moves {
            std::fs::rename(&from, &to)?;
        }
        #[cfg(unix)]
        if let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::File::open(parent)?.sync_all()?;
        }
    }
    Ok(dest)
}

impl SyncDb {
    pub fn open(root: &Path, device_id: &str, limits: SyncLimits) -> Result<Self, MemoryError> {
        let dir = ensure_dir_no_symlinks(root, Path::new(SYNC_DIR))?;
        let db_path = dir.join(SYNC_DB_FILE);
        quarantine_orphan_sidecars(&db_path)?;
        let open_once = || -> Result<Self, MemoryError> {
            let conn = Connection::open(&db_path)?;
            conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;

            let check: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
            if check != "ok" {
                return Err(MemoryError::Sqlite(corrupt_error(format!(
                    "sync.sqlite quick_check failed: {check}"
                ))));
            }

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
            conn.pragma_update(None, "synchronous", "FULL")?;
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

            let last_ms = get_meta_u64(&conn, "hlc_ms")?.unwrap_or(0);
            let last_c = get_meta_u64(&conn, "hlc_c")?.unwrap_or(0) as u32;
            let db = Self {
                conn,
                dir: dir.clone(),
                device_id: device_id.to_owned(),
                limits,
                clock: HlcClock::new(last_ms, last_c),
            };
            let tx = db.conn.unchecked_transaction()?;
            let fresh = get_meta(&tx, "device_id")?.is_none();
            set_meta_if_absent(&tx, "device_id", device_id)?;
            set_meta_if_absent(&tx, "local_seq", "0")?;
            set_meta_if_absent(&tx, "hlc_ms", "0")?;
            set_meta_if_absent(&tx, "hlc_c", "0")?;
            set_meta_if_absent(&tx, "snapshot_needed", "0")?;
            set_meta_if_absent(&tx, "protocol_version", &SYNC_PROTOCOL_VERSION.to_string())?;
            db.reconcile_sequence(fresh)?;
            tx.commit()?;
            Ok(db)
        };

        match open_once() {
            Ok(db) => Ok(db),
            Err(MemoryError::Sqlite(ref err)) if is_sqlite_corruption(err) => {
                quarantine_sqlite(&db_path, true)?;
                open_once()
            }
            Err(err) => Err(err),
        }
    }

    // Persist before SQLite commits so even a lost journal cannot reuse a published sequence.
    fn persist_sequence(&self, seq: u64) -> Result<(), MemoryError> {
        let value = i64::try_from(seq)
            .map_err(|_| MemoryError::InvalidRequest("sync sequence exhausted".into()))?
            .to_string();
        set_meta(&self.conn, "local_seq", &value)?;
        crate::io::atomic_write(&self.dir, Path::new(SEQ_FLOOR), value.as_bytes())
    }

    fn reconcile_sequence(&self, fresh: bool) -> Result<(), MemoryError> {
        let saved = crate::io::safe_read_to_string(&self.dir, Path::new(SEQ_FLOOR))?
            .map(|s| {
                s.parse::<u64>()
                    .map_err(|_| MemoryError::InvalidRequest("invalid sync sequence floor".into()))
            })
            .transpose()?;
        let origin = &self.device_id;
        let local = self.local_seq()?;
        let last_op: i64 = self.conn.query_row(
            "SELECT coalesce(max(seq),0) FROM sync_ops WHERE origin=?1",
            [origin],
            |r| r.get(0),
        )?;
        let mut seq = local
            .max(saved.unwrap_or(0))
            .max(last_op.max(0) as u64)
            .max(self.version_vector()?.get(origin))
            .max(self.floor_vector()?.get(origin));
        let mut peers = self
            .conn
            .prepare("SELECT ack_vector_json FROM sync_peers")?;
        for row in peers.query_map([], |r| r.get::<_, String>(0))? {
            seq = seq.max(serde_json::from_str::<MemoryVersionVector>(&row?)?.get(origin));
        }
        if fresh && saved.is_none() {
            for entry in std::fs::read_dir(&self.dir)? {
                let name = entry?.file_name();
                if name.as_encoded_bytes().starts_with(b"sync.sqlite.corrupt-")
                    || name.as_encoded_bytes().starts_with(b"sync.sqlite.orphan-")
                {
                    // Older installations have no durable counter. Advertise the gap for snapshot repair.
                    seq = seq.max(crate::io::now_ms().saturating_mul(1000));
                    break;
                }
            }
        }
        if seq > local {
            self.advance_version_vector(origin, seq)?;
            self.advance_floor_vector(origin, seq)?;
            if fresh {
                self.set_snapshot_needed(true)?;
            }
        }
        if seq > local || (seq > 0 && saved != Some(seq)) {
            self.persist_sequence(seq)?;
        }
        Ok(())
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
            .execute(params![
                origin,
                i64::try_from(seq)
                    .map_err(|_| MemoryError::InvalidRequest("invalid sync sequence".into()))?
            ])?;
        Ok(())
    }

    pub fn advance_floor_vector(&self, origin: &str, floor_seq: u64) -> Result<(), MemoryError> {
        self.conn
            .prepare_cached(
                "INSERT INTO sync_floor_vector (origin, floor_seq) VALUES (?1, ?2)
                 ON CONFLICT(origin) DO UPDATE SET floor_seq = MAX(floor_seq, excluded.floor_seq)",
            )?
            .execute(params![
                origin,
                i64::try_from(floor_seq).map_err(|_| MemoryError::InvalidRequest(
                    "invalid sync floor sequence".into()
                ))?
            ])?;
        Ok(())
    }

    /// Merges a snapshot's version vector into both local `version_vector` and `floor_vector`
    /// and clears local `snapshot_needed`.
    pub fn apply_snapshot_vector(&self, vector: &MemoryVersionVector) -> Result<(), MemoryError> {
        let tx = self.conn.unchecked_transaction()?;
        for (origin, &seq) in &vector.entries {
            self.advance_version_vector(origin, seq)?;
            if origin != &self.device_id {
                self.advance_floor_vector(origin, seq)?;
            }
        }
        self.reconcile_sequence(false)?;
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
        let tx = self.conn.unchecked_transaction()?;
        let seq = self
            .local_seq()?
            .checked_add(1)
            .filter(|seq| *seq <= i64::MAX as u64)
            .ok_or_else(|| MemoryError::InvalidRequest("sync sequence exhausted".into()))?;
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
        self.advance_version_vector(&self.device_id, seq)?;
        self.persist_sequence(seq)?;
        tx.commit()?;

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

#[cfg(test)]
mod corruption_tests {
    use super::*;

    #[test]
    fn sync_db_open_quarantines_corrupt_db_recreates_and_sets_snapshot_needed() {
        let dir = tempfile::tempdir().unwrap();
        let sync_dir = dir.path().join(SYNC_DIR);
        std::fs::create_dir_all(&sync_dir).unwrap();
        let db_path = sync_dir.join(SYNC_DB_FILE);
        std::fs::write(&db_path, b"not a valid sqlite database header at all").unwrap();
        std::fs::write(sync_dir.join("sync.sqlite-wal"), b"stale wal").unwrap();
        std::fs::write(sync_dir.join("sync.sqlite-shm"), b"stale shm").unwrap();

        let mut db = SyncDb::open(dir.path(), "dev-corrupt", SyncLimits::default())
            .expect("corrupt sync.sqlite must be quarantined and recreated");
        assert!(
            db.snapshot_needed().unwrap(),
            "recovered sync.sqlite must set snapshot_needed=1"
        );
        let quarantined: Vec<_> = std::fs::read_dir(&sync_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("sync.sqlite.corrupt-"))
            .collect();
        assert!(
            quarantined
                .iter()
                .any(|n| !n.ends_with("-wal") && !n.ends_with("-shm")),
            "expected quarantined corrupt db file, found {quarantined:?}"
        );
        // Stale -wal must never remain with its old bytes to poison the recreated DB.
        let wal_bytes = std::fs::read(sync_dir.join("sync.sqlite-wal")).unwrap_or_default();
        assert_ne!(wal_bytes, b"stale wal");

        let op = db
            .append_local_op(
                "notes/recovered.md",
                MemoryOpKind::Put,
                None,
                Some("ok".to_owned()),
                None,
                None,
                1_700_000_000_001,
            )
            .unwrap();
        assert!(op.seq > 1);
        assert_eq!(db.floor_vector().unwrap().get("dev-corrupt"), op.seq - 1);
    }

    #[test]
    fn quarantine_requires_main_before_moving_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(SYNC_DIR).join(SYNC_DB_FILE);
        let parent = db.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        std::fs::write(sidecar_path(&db, "-wal"), b"orphan").unwrap();
        let shm = sidecar_path(&db, "-shm");
        std::fs::create_dir(&shm).unwrap();
        assert!(SyncDb::open(dir.path(), "dev", SyncLimits::default()).is_err());
        assert!(!db.exists());
        std::fs::remove_dir(&shm).unwrap();
        std::fs::write(shm, b"shm").unwrap();
        drop(SyncDb::open(dir.path(), "dev", SyncLimits::default()).unwrap());
        assert!(db.is_file());
        for (suffix, bytes) in [("-wal", &b"orphan"[..]), ("-shm", &b"shm"[..])] {
            assert!(std::fs::read_dir(parent).unwrap().any(|entry| {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy();
                name.contains(".orphan-")
                    && name.ends_with(suffix)
                    && std::fs::read(path).unwrap() == bytes
            }));
        }

        let dir = tempfile::tempdir().unwrap();
        let wal = dir.path().join("db-wal");
        std::fs::write(&wal, b"committed").unwrap();
        assert!(quarantine_sqlite(&dir.path().join("db"), true).is_err());
        assert_eq!(std::fs::read(&wal).unwrap(), b"committed");
        let main = dir.path().join("db");
        std::fs::write(&main, b"first").unwrap();
        let first = quarantine_sqlite(&main, true).unwrap();
        std::fs::rename(&first, &main).unwrap();
        std::fs::write(&wal, b"second").unwrap();
        let second = quarantine_sqlite(&main, true).unwrap();
        assert_eq!(
            std::fs::read(sidecar_path(&first, "-wal")).unwrap(),
            b"committed"
        );
        assert_eq!(
            std::fs::read(sidecar_path(&second, "-wal")).unwrap(),
            b"second"
        );
    }

    #[test]
    fn sync_db_open_recovers_from_interior_btree_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let peer;
        {
            let mut db = SyncDb::open(dir.path(), "dev-btree", SyncLimits::default()).unwrap();
            for i in 0..8u64 {
                db.append_local_op(
                    &format!("notes/k-{i}.md"),
                    MemoryOpKind::Put,
                    None,
                    Some("x".repeat(1024)),
                    None,
                    None,
                    1_700_000_000_100 + i,
                )
                .unwrap();
            }
            peer = db.version_vector().unwrap();
            db.run_incremental_vacuum_with_checkpoint(true).unwrap();
        }
        let db_path = dir.path().join(SYNC_DIR).join(SYNC_DB_FILE);
        let mut raw = std::fs::read(&db_path).unwrap();
        assert!(raw.len() > 4096);
        let end = 8192.min(raw.len());
        for b in &mut raw[4096..end] {
            *b = 0xFF;
        }
        std::fs::write(&db_path, &raw).unwrap();

        let mut db = SyncDb::open(dir.path(), "dev-btree", SyncLimits::default())
            .expect("interior B-tree corruption must quarantine and recreate");
        assert!(db.snapshot_needed().unwrap());
        let append = |db: &mut SyncDb| {
            db.append_local_op(
                "projects/alpha.md",
                MemoryOpKind::Put,
                None,
                Some("new".into()),
                None,
                None,
                1_700_000_000_200,
            )
            .unwrap()
        };
        let other_dir = tempfile::tempdir().unwrap();
        let mut other = crate::MemoryStore::open(other_dir.path(), "peer").unwrap();
        other.sync_db.apply_snapshot_vector(&peer).unwrap();
        let first = append(&mut db);
        assert_eq!(first.origin, "dev-btree");
        assert_eq!(first.seq, peer.get("dev-btree") + 1);
        assert_eq!(
            other
                .apply_remote_ops(std::slice::from_ref(&first), first.hlc.ms)
                .unwrap()
                .applied_ops,
            1
        );
        assert_eq!(
            db.ops_since(&peer, 10, 8192).unwrap().0,
            std::slice::from_ref(&first)
        );
        db.apply_snapshot_vector(&peer).unwrap();
        drop(db);
        let mut store = crate::MemoryStore::open(dir.path(), "dev-btree").unwrap();
        assert_eq!(store.device_id(), first.origin);
        let db = &mut store.sync_db;
        let next = append(db);
        assert_eq!(next.origin, first.origin);
        assert_eq!(
            other
                .apply_remote_ops(std::slice::from_ref(&next), next.hlc.ms)
                .unwrap()
                .applied_ops,
            1
        );
        assert_eq!(next.seq, first.seq + 1);
        assert_eq!(db.ops_since(&peer, 10, 8192).unwrap().0.len(), 2);
        let mut snapshot = db.version_vector().unwrap();
        snapshot.entries.insert(next.origin, 42);
        db.apply_snapshot_vector(&snapshot).unwrap();
        assert_eq!(append(db).seq, 43);
        snapshot.entries.insert(first.origin.clone(), 64);
        db.record_peer_ack("peer", None, None, &snapshot, first.hlc.ms)
            .unwrap();
        db.apply_snapshot_vector(&peer).unwrap();
        assert_eq!(append(db).seq, 65);
        snapshot.entries.insert(first.origin, u64::MAX);
        assert!(db.apply_snapshot_vector(&snapshot).is_err());
        assert!(
            db.record_peer_ack("peer", None, None, &snapshot, first.hlc.ms)
                .is_err()
        );
        assert_eq!(db.local_seq().unwrap(), 65);
    }
}
