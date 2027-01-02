//! Per-artifact private storage for `window.goat.storage`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::{
    ARTIFACT_KV_MAX_KEY_BYTES, ARTIFACT_KV_MAX_KEYS, ARTIFACT_KV_MAX_TOTAL_BYTES,
    ARTIFACT_KV_MAX_VALUE_BYTES, ARTIFACT_KV_MAX_WRITES_PER_MINUTE, ARTIFACT_MIN_FREE_DISK_BYTES,
    ArtifactId,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

mod revisions;
pub use revisions::{KvChange, KvChanges, KvNews, KvOp};

const WINDOW_MS: u64 = 60_000;
/// Folder of the per-artifact files under the store root.
pub const KV_DIR: &str = "kv";

/// Limits applied independently to each artifact, plus the volume's free-space floor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvLimits {
    pub max_key_bytes: u64,
    pub max_value_bytes: u64,
    pub max_keys: u64,
    pub max_total_bytes: u64,
    pub max_writes_per_minute: u32,
    /// Free bytes the volume must keep before a `set` (the store's 512 MiB floor, P1-A section 6).
    /// [super::ArtifactStore::open] sets it from `ArtifactLimits::min_free_disk_bytes`, so one
    /// floor guards every write into the store.
    pub min_free_disk_bytes: u64,
}

impl Default for KvLimits {
    fn default() -> Self {
        Self {
            max_key_bytes: ARTIFACT_KV_MAX_KEY_BYTES,
            max_value_bytes: ARTIFACT_KV_MAX_VALUE_BYTES,
            max_keys: ARTIFACT_KV_MAX_KEYS,
            max_total_bytes: ARTIFACT_KV_MAX_TOTAL_BYTES,
            max_writes_per_minute: ARTIFACT_KV_MAX_WRITES_PER_MINUTE,
            min_free_disk_bytes: ARTIFACT_MIN_FREE_DISK_BYTES,
        }
    }
}

/// Stable, value-free storage error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KvErrorCode {
    InvalidKey,
    ValueTooLarge,
    QuotaExceeded,
    RateLimited,
    /// The entry is not at the revision the caller saw.
    Conflict,
    /// The caller's guard refused the write once the writer lock was held (P1-C review r2).
    Refused,
    /// The volume is below the free-space floor, or its free space could not be read.
    DiskSpaceLow,
    Io,
    Corrupt,
    Sqlite,
}

impl KvErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidKey => "invalid_key",
            Self::ValueTooLarge => "value_too_large",
            Self::QuotaExceeded => "quota_exceeded",
            Self::RateLimited => "rate_limited",
            Self::Conflict => "conflict",
            Self::Refused => "refused",
            Self::DiskSpaceLow => "disk_space_low",
            Self::Io => "io_error",
            Self::Corrupt => "corrupt",
            Self::Sqlite => "sqlite_error",
        }
    }
}

/// Contains no keys, values, or paths.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("artifact kv: {} ({detail})", code.as_str())]
pub struct KvError {
    pub code: KvErrorCode,
    pub detail: &'static str,
}

fn error(code: KvErrorCode, detail: &'static str) -> KvError {
    KvError { code, detail }
}

fn io(_: std::io::Error) -> KvError {
    error(KvErrorCode::Io, "storage filesystem operation failed")
}

fn sql(e: rusqlite::Error) -> KvError {
    let code = match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
            KvErrorCode::Corrupt
        }
        _ => KvErrorCode::Sqlite,
    };
    error(code, "storage database operation failed")
}

fn store_error(e: super::ArtifactStoreError) -> KvError {
    let code = match e.code.as_str() {
        "io_error" => KvErrorCode::Io,
        "corrupt" => KvErrorCode::Corrupt,
        _ => KvErrorCode::Sqlite,
    };
    error(code, "storage database operation failed")
}

/// Logical byte usage, including UTF-8 key and value bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KvUsage {
    pub keys: u64,
    pub bytes: u64,
}

struct Inner {
    dir: PathBuf,
    limits: KvLimits,
    clock: super::Clock,
    writes: Mutex<HashMap<ArtifactId, VecDeque<u64>>>,
    changes: KvChanges,
}

/// One write of a caller that names itself and, when it has one, the revision it saw.
#[derive(Debug, Clone, Copy)]
pub struct KvPut<'a> {
    pub key: &'a str,
    pub value: &'a str,
    pub expected_rev: Option<u64>,
    /// Who writes, for the readers of [KvChanges].
    pub source: &'a str,
}

/// The source of a write by the host itself.
pub const HOST_SOURCE: &str = "host";
/// Copies of values that lost against another writer: `conflict/<key>/<ms>`.
pub const CONFLICT_PREFIX: &str = "conflict/";

/// Clones share the same lock and rate-limit state.
#[derive(Clone)]
pub struct ArtifactKv {
    inner: Arc<Inner>,
}

impl ArtifactKv {
    pub fn new(kv_dir: PathBuf, limits: KvLimits, clock: super::Clock) -> Self {
        // SQLite's no-follow open refuses a symlink anywhere in the path, and ordinary data dirs
        // sit below one (macOS `/var -> /private/var`, every temp dir there): resolve the folder's
        // ancestors once, as the store resolves its data dir. The kv folder itself, its database
        // and sidecars stay under the no-symlink checks.
        let kv_dir = match (kv_dir.parent(), kv_dir.file_name()) {
            (Some(parent), Some(name)) => std::fs::canonicalize(parent)
                .map(|parent| parent.join(name))
                .unwrap_or(kv_dir),
            _ => kv_dir,
        };
        Self {
            inner: Arc::new(Inner {
                dir: kv_dir,
                limits,
                clock,
                writes: Mutex::new(HashMap::new()),
                changes: KvChanges::default(),
            }),
        }
    }

    pub fn changes(&self) -> &KvChanges {
        &self.inner.changes
    }

    fn lock(&self) -> Result<MutexGuard<'_, HashMap<ArtifactId, VecDeque<u64>>>, KvError> {
        self.inner
            .writes
            .lock()
            .map_err(|_| error(KvErrorCode::Io, "storage lock unavailable"))
    }

    fn path(&self, id: &ArtifactId) -> Result<PathBuf, KvError> {
        if !id.is_well_formed() {
            return Err(error(KvErrorCode::InvalidKey, "invalid artifact id"));
        }
        Ok(self.inner.dir.join(format!("{}.sqlite", id.as_str())))
    }

    fn validate_key(&self, key: &str) -> Result<(), KvError> {
        if key.is_empty()
            || key.len() as u64 > self.inner.limits.max_key_bytes
            || key.chars().any(char::is_control)
        {
            return Err(error(KvErrorCode::InvalidKey, "invalid storage key"));
        }
        Ok(())
    }

    // Check the directory itself without following symlinks, including on read and removal paths.
    fn directory(&self, create: bool) -> Result<bool, KvError> {
        match std::fs::symlink_metadata(&self.inner.dir) {
            Ok(meta) if meta.file_type().is_dir() => return Ok(true),
            Ok(_) => {
                return Err(error(
                    KvErrorCode::Io,
                    "storage directory is not a directory",
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
        if !create {
            return Ok(false);
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.inner.dir).map_err(io)?;
        let meta = std::fs::symlink_metadata(&self.inner.dir).map_err(io)?;
        if !meta.file_type().is_dir() {
            return Err(error(
                KvErrorCode::Io,
                "storage directory is not a directory",
            ));
        }
        Ok(true)
    }

    fn open(&self, path: &Path, create: bool) -> Result<Option<Connection>, KvError> {
        if !self.directory(create)? {
            return Ok(None);
        }
        if !create {
            match std::fs::symlink_metadata(path) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(io(e)),
            }
        }
        let mut conn = super::sqlite::open_raw(path, create).map_err(store_error)?;
        let version = match super::sqlite::user_version(&conn) {
            Ok(version) => version,
            Err(e) => {
                // The shared helper deliberately erases SQLite's error details. Preserve the
                // corruption code without exposing the underlying message or path.
                if let Err(sqlite_error) =
                    conn.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                {
                    return Err(sql(sqlite_error));
                }
                return Err(store_error(e));
            }
        };
        if version > 1 {
            return Err(error(KvErrorCode::Corrupt, "schema_too_new"));
        }
        super::sqlite::configure(&conn).map_err(store_error)?;
        if version == 0 {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            // Another connection may have initialized the file while this one waited.
            let current = super::sqlite::user_version(&tx).map_err(store_error)?;
            if current > 1 {
                return Err(error(KvErrorCode::Corrupt, "schema_too_new"));
            }
            if current == 0 {
                tx.execute_batch("CREATE TABLE kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at_ms INTEGER NOT NULL) STRICT;").map_err(sql)?;
                tx.pragma_update(None, "user_version", 1).map_err(sql)?;
            }
            tx.commit().map_err(sql)?;
            super::sqlite::harden_files(path).map_err(store_error)?;
        }
        Ok(Some(conn))
    }

    fn rate_check(
        &self,
        rates: &mut HashMap<ArtifactId, VecDeque<u64>>,
        id: &ArtifactId,
        now: u64,
    ) -> Result<(), KvError> {
        rates.retain(|_, times| {
            times.retain(|&time| now.saturating_sub(time) < WINDOW_MS);
            !times.is_empty()
        });
        if rates.get(id).map_or(0, VecDeque::len)
            >= self.inner.limits.max_writes_per_minute as usize
        {
            return Err(error(
                KvErrorCode::RateLimited,
                "storage write rate exceeded",
            ));
        }
        Ok(())
    }

    pub fn get(&self, id: &ArtifactId, key: &str) -> Result<Option<String>, KvError> {
        let path = self.path(id)?;
        self.validate_key(key)?;
        let _guard = self.lock()?;
        let Some(conn) = self.open(&path, false)? else {
            return Ok(None);
        };
        conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(sql)
    }

    /// The value of `key` and its revision.
    pub fn get_with_rev(
        &self,
        id: &ArtifactId,
        key: &str,
    ) -> Result<Option<(String, u64)>, KvError> {
        let path = self.path(id)?;
        self.validate_key(key)?;
        let _guard = self.lock()?;
        let Some(mut conn) = self.open(&path, false)? else {
            return Ok(None);
        };
        revisions::ensure(&mut conn)?;
        revisions::entry(&conn, key)
    }

    /// The store's free-space floor before a write, failing closed when the volume's free space
    /// cannot be read. Measured on the store root (the kv folder's parent, on the same volume),
    /// which exists before the first write creates the folder.
    fn check_free_space(&self) -> Result<(), KvError> {
        let dir = &self.inner.dir;
        let volume = dir.parent().unwrap_or(dir);
        match super::disk::available_bytes(volume) {
            Some(free) if free >= self.inner.limits.min_free_disk_bytes => Ok(()),
            Some(_) => Err(error(
                KvErrorCode::DiskSpaceLow,
                "the data volume is low on free space",
            )),
            None => Err(error(
                KvErrorCode::DiskSpaceLow,
                "free disk space could not be read",
            )),
        }
    }

    pub fn set(&self, id: &ArtifactId, key: &str, value: &str) -> Result<(), KvError> {
        self.set_guarded(id, key, value, &|| true)
    }

    /// [Self::set] that asks `guard` once the writer lock is held, right before the write: a
    /// caller whose right to write ended while it waited for the lock writes nothing (`Refused`).
    pub fn set_guarded(
        &self,
        id: &ArtifactId,
        key: &str,
        value: &str,
        guard: &dyn Fn() -> bool,
    ) -> Result<(), KvError> {
        let put = KvPut {
            key,
            value,
            expected_rev: None,
            source: HOST_SOURCE,
        };
        self.put(id, put, guard).map(|_| ())
    }

    /// Writes only over the revision the caller saw and answers the new one. `Conflict` leaves the
    /// newer value as it is.
    pub fn set_with_rev(
        &self,
        id: &ArtifactId,
        key: &str,
        value: &str,
        expected_rev: Option<u64>,
    ) -> Result<u64, KvError> {
        let put = KvPut {
            key,
            value,
            expected_rev,
            source: HOST_SOURCE,
        };
        self.put(id, put, &|| true)
    }

    /// Every write of a value. `guard` as in [Self::set_guarded].
    pub fn put(
        &self,
        id: &ArtifactId,
        put: KvPut<'_>,
        guard: &dyn Fn() -> bool,
    ) -> Result<u64, KvError> {
        let KvPut { key, value, .. } = put;
        let path = self.path(id)?;
        self.validate_key(key)?;
        if value.len() as u64 > self.inner.limits.max_value_bytes {
            return Err(error(KvErrorCode::ValueTooLarge, "storage value too large"));
        }
        let mut rates = self.lock()?;
        if !guard() {
            return Err(error(KvErrorCode::Refused, "storage write refused"));
        }
        self.check_free_space()?;
        let now = (self.inner.clock)();
        self.rate_check(&mut rates, id, now)?;
        let mut conn = self
            .open(&path, true)?
            .ok_or_else(|| error(KvErrorCode::Io, "storage directory unavailable"))?;
        revisions::ensure(&mut conn)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql)?;
        revisions::check(&tx, key, put.expected_rev)?;
        tx.execute("INSERT INTO kv (key, value, updated_at_ms) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms", params![key, value, i64::try_from(now).unwrap_or(i64::MAX)]).map_err(sql)?;
        let usage = read_usage(&tx)?;
        if usage.keys > self.inner.limits.max_keys
            || usage.bytes > self.inner.limits.max_total_bytes
        {
            return Err(error(KvErrorCode::QuotaExceeded, "storage quota exceeded"));
        }
        let rev = revisions::current(&tx, key)?;
        super::sqlite::harden_files(&path).map_err(store_error)?;
        tx.commit().map_err(sql)?;
        self.inner
            .changes
            .publish(id, key, rev, KvOp::Set, put.source);
        rates.entry(id.clone()).or_default().push_back(now);
        super::sqlite::harden_files(&path).map_err(store_error)?;
        Ok(rev)
    }

    pub fn delete(&self, id: &ArtifactId, key: &str) -> Result<bool, KvError> {
        self.delete_guarded(id, key, None, HOST_SOURCE, &|| true)
    }

    /// [Self::delete] of the revision the caller saw, with `guard` as in [Self::set_guarded].
    pub fn delete_guarded(
        &self,
        id: &ArtifactId,
        key: &str,
        expected_rev: Option<u64>,
        source: &str,
        guard: &dyn Fn() -> bool,
    ) -> Result<bool, KvError> {
        let path = self.path(id)?;
        self.validate_key(key)?;
        let mut rates = self.lock()?;
        if !guard() {
            return Err(error(KvErrorCode::Refused, "storage write refused"));
        }
        let now = (self.inner.clock)();
        self.rate_check(&mut rates, id, now)?;
        let removed = if let Some(mut conn) = self.open(&path, false)? {
            revisions::ensure(&mut conn)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            let rev = revisions::check(&tx, key, expected_rev)?;
            let removed = tx
                .execute("DELETE FROM kv WHERE key = ?1", [key])
                .map_err(sql)?
                != 0;
            super::sqlite::harden_files(&path).map_err(store_error)?;
            tx.commit().map_err(sql)?;
            if removed {
                self.inner
                    .changes
                    .publish(id, key, rev, KvOp::Delete, source);
            }
            super::sqlite::harden_files(&path).map_err(store_error)?;
            removed
        } else if expected_rev.is_some_and(|rev| rev != 0) {
            return Err(error(KvErrorCode::Conflict, "the storage entry changed"));
        } else {
            false
        };
        rates.entry(id.clone()).or_default().push_back(now);
        Ok(removed)
    }

    pub fn keys(&self, id: &ArtifactId) -> Result<Vec<String>, KvError> {
        let path = self.path(id)?;
        let _guard = self.lock()?;
        let Some(conn) = self.open(&path, false)? else {
            return Ok(Vec::new());
        };
        let mut stmt = conn
            .prepare("SELECT key FROM kv ORDER BY key")
            .map_err(sql)?;
        let rows = stmt.query_map([], |row| row.get(0)).map_err(sql)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql)
    }

    pub fn usage(&self, id: &ArtifactId) -> Result<KvUsage, KvError> {
        let path = self.path(id)?;
        let _guard = self.lock()?;
        let Some(conn) = self.open(&path, false)? else {
            return Ok(KvUsage::default());
        };
        read_usage(&conn)
    }

    pub fn remove_artifact(&self, id: &ArtifactId) -> Result<(), KvError> {
        let path = self.path(id)?;
        let mut rates = self.lock()?;
        if self.directory(false)? {
            remove_files(&path)?;
            super::blobs::sync_dir(&self.inner.dir).map_err(io)?;
        }
        rates.remove(id);
        Ok(())
    }

    /// Removes every storage file whose artifact is not kept.
    #[cfg(test)]
    fn sweep_orphans(&self, keep: &dyn Fn(&ArtifactId) -> bool) -> Result<u64, KvError> {
        let mut removed = 0;
        for id in self.stored_ids()?.iter().filter(|id| !keep(id)) {
            self.remove_artifact(id)?;
            removed += 1;
        }
        Ok(removed)
    }

    /// The artifacts that have a storage file.
    pub(super) fn stored_ids(&self) -> Result<Vec<ArtifactId>, KvError> {
        let _rates = self.lock()?;
        if !self.directory(false)? {
            return Ok(Vec::new());
        }
        let mut ids = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(&self.inner.dir).map_err(io)? {
            let entry = entry.map_err(io)?;
            // Inspect every entry so an unreadable entry cannot silently evade the sweep.
            entry.file_type().map_err(io)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let base = name
                .strip_suffix(".sqlite")
                .or_else(|| name.strip_suffix(".sqlite-wal"))
                .or_else(|| name.strip_suffix(".sqlite-shm"));
            if let Some(base) = base {
                let id = ArtifactId::new(base);
                if id.is_well_formed() {
                    ids.insert(id);
                }
            }
        }
        Ok(ids.into_iter().collect())
    }
}

fn read_usage(conn: &Connection) -> Result<KvUsage, KvError> {
    let (keys, bytes): (i64, i64) = conn
        .query_row(
            "SELECT count(*), coalesce(sum(octet_length(key) + octet_length(value)), 0) FROM kv",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql)?;
    Ok(KvUsage {
        keys: u64::try_from(keys)
            .map_err(|_| error(KvErrorCode::Corrupt, "invalid storage usage"))?,
        bytes: u64::try_from(bytes)
            .map_err(|_| error(KvErrorCode::Corrupt, "invalid storage usage"))?,
    })
}

fn remove_files(path: &Path) -> Result<(), KvError> {
    for file in [
        path.to_path_buf(),
        super::sqlite::sidecar(path, "-wal"),
        super::sqlite::sidecar(path, "-shm"),
    ] {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tempfile::TempDir;

    /// Limits without the free-space floor, so these tests never depend on the machine's disk.
    fn free(limits: KvLimits) -> KvLimits {
        KvLimits {
            min_free_disk_bytes: 0,
            ..limits
        }
    }

    fn full_volume() -> KvLimits {
        KvLimits {
            min_free_disk_bytes: u64::MAX,
            ..KvLimits::default()
        }
    }

    fn fixture(limits: KvLimits) -> (TempDir, ArtifactKv, Arc<AtomicU64>, ArtifactId) {
        let dir = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicU64::new(1));
        let clock_now = Arc::clone(&now);
        let kv = ArtifactKv::new(
            dir.path().join("kv"),
            free(limits),
            Arc::new(move || clock_now.load(Ordering::SeqCst)),
        );
        (dir, kv, now, id('a'))
    }

    fn id(c: char) -> ArtifactId {
        ArtifactId::new(format!("art_{}", c.to_string().repeat(32)))
    }

    #[test]
    fn round_trip_and_persistence() {
        let (dir, kv, _, id) = fixture(KvLimits::default());
        assert_eq!(kv.get(&id, "missing").unwrap(), None);
        assert_eq!(kv.keys(&id).unwrap(), Vec::<String>::new());
        assert_eq!(kv.usage(&id).unwrap(), KvUsage::default());
        assert!(!dir.path().join("kv").exists());
        kv.set(&id, "é", "🌟").unwrap();
        let db = Connection::open(kv.path(&id).unwrap()).unwrap();
        let mode: i64 = db
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 2);
        kv.set(&id, "a", "one").unwrap();
        assert_eq!(kv.keys(&id).unwrap(), ["a", "é"]);
        assert_eq!(kv.usage(&id).unwrap(), KvUsage { keys: 2, bytes: 10 });
        let reopened = ArtifactKv::new(
            dir.path().join("kv"),
            free(KvLimits::default()),
            Arc::new(|| 100),
        );
        assert_eq!(reopened.get(&id, "é").unwrap().as_deref(), Some("🌟"));
        assert!(reopened.delete(&id, "é").unwrap());
        assert!(!reopened.delete(&id, "é").unwrap());
    }

    /// The store's free-space floor (P1-A section 6) guards storage writes too: below it a set
    /// writes nothing, while reads and deletes still run so a full volume can be freed.
    #[test]
    fn a_set_below_the_free_space_floor_writes_nothing_and_a_delete_still_runs() {
        let (dir, kv, _, id) = fixture(KvLimits::default());
        kv.set(&id, "k", "v").unwrap();
        let full = ArtifactKv::new(dir.path().join("kv"), full_volume(), Arc::new(|| 1));
        let code = |e: KvError| e.code;
        assert_eq!(
            full.set(&id, "k", "w").map_err(code),
            Err(KvErrorCode::DiskSpaceLow)
        );
        assert_eq!(
            full.set(&id, "n", "w").map_err(code),
            Err(KvErrorCode::DiskSpaceLow)
        );
        assert_eq!(full.get(&id, "k").unwrap().as_deref(), Some("v"));
        assert_eq!(full.usage(&id).unwrap(), KvUsage { keys: 1, bytes: 2 });
        assert!(full.delete(&id, "k").unwrap());

        // A refused first write creates no folder and no file.
        let fresh = tempfile::tempdir().unwrap();
        let empty = ArtifactKv::new(fresh.path().join("kv"), full_volume(), Arc::new(|| 1));
        assert_eq!(
            empty.set(&id, "k", "v").map_err(code),
            Err(KvErrorCode::DiskSpaceLow)
        );
        assert!(!fresh.path().join("kv").exists());
    }

    /// Free space that cannot be read fails closed, as it does for the blob writer.
    #[test]
    fn unreadable_free_space_refuses_a_set() {
        let dir = tempfile::tempdir().unwrap();
        let kv = ArtifactKv::new(
            dir.path().join("gone").join("kv"),
            free(KvLimits::default()),
            Arc::new(|| 1),
        );
        assert_eq!(
            kv.set(&id('a'), "k", "v").unwrap_err().code,
            KvErrorCode::DiskSpaceLow
        );
    }

    /// P1-C review r2: a writer whose right ended while it waited for the lock writes nothing and
    /// spends no rate budget.
    #[test]
    fn a_refused_guard_writes_nothing() {
        let limits = KvLimits {
            max_writes_per_minute: 1,
            ..KvLimits::default()
        };
        let (dir, kv, _, id) = fixture(limits);
        let refused = |e: KvError| e.code;
        assert_eq!(
            kv.set_guarded(&id, "k", "v", &|| false).map_err(refused),
            Err(KvErrorCode::Refused)
        );
        assert_eq!(
            kv.delete_guarded(&id, "k", None, HOST_SOURCE, &|| false)
                .map_err(refused),
            Err(KvErrorCode::Refused)
        );
        assert!(!dir.path().join("kv").exists(), "nothing was created");
        kv.set_guarded(&id, "k", "v", &|| true).unwrap();
        assert_eq!(kv.get(&id, "k").unwrap().as_deref(), Some("v"));
    }

    #[test]
    fn validates_keys_and_artifact_ids() {
        let (_dir, kv, _, id) = fixture(KvLimits::default());
        for key in [
            "".to_owned(),
            "x".repeat(513),
            "a\nb".to_owned(),
            "\u{7f}".to_owned(),
        ] {
            assert_eq!(
                kv.set(&id, &key, "v").unwrap_err().code,
                KvErrorCode::InvalidKey
            );
            assert_eq!(kv.get(&id, &key).unwrap_err().code, KvErrorCode::InvalidKey);
        }
        let bad = ArtifactId::new("../escape");
        assert_eq!(
            kv.set(&bad, "a", "v").unwrap_err().code,
            KvErrorCode::InvalidKey
        );
        assert_eq!(
            kv.remove_artifact(&bad).unwrap_err().code,
            KvErrorCode::InvalidKey
        );
    }

    #[test]
    fn value_size_boundary() {
        let (_dir, kv, _, id) = fixture(KvLimits::default());
        kv.set(&id, "k", &"v".repeat(256 * 1024)).unwrap();
        assert_eq!(
            kv.set(&id, "k", &"v".repeat(256 * 1024 + 1))
                .unwrap_err()
                .code,
            KvErrorCode::ValueTooLarge
        );
        assert_eq!(kv.get(&id, "k").unwrap().unwrap().len(), 256 * 1024);
    }

    #[test]
    fn key_count_quota_allows_overwrite() {
        let limits = KvLimits {
            max_writes_per_minute: 2000,
            ..KvLimits::default()
        };
        let (_dir, kv, _, id) = fixture(limits);
        for i in 0..1000 {
            kv.set(&id, &format!("k{i}"), "v").unwrap();
        }
        assert_eq!(
            kv.set(&id, "extra", "v").unwrap_err().code,
            KvErrorCode::QuotaExceeded
        );
        kv.set(&id, "k0", "new").unwrap();
        assert_eq!(kv.usage(&id).unwrap().keys, 1000);
        assert_eq!(kv.get(&id, "k0").unwrap().as_deref(), Some("new"));
    }

    #[test]
    fn byte_quota_rolls_back_and_counts_utf8() {
        let limits = KvLimits {
            max_total_bytes: 7,
            ..KvLimits::default()
        };
        let (_dir, kv, _, id) = fixture(limits);
        kv.set(&id, "é", "12345").unwrap();
        assert_eq!(
            kv.set(&id, "é", "123456").unwrap_err().code,
            KvErrorCode::QuotaExceeded
        );
        assert_eq!(kv.get(&id, "é").unwrap().as_deref(), Some("12345"));
        kv.set(&id, "é", "1").unwrap();
        kv.set(&id, "x", "123").unwrap();
        assert_eq!(kv.usage(&id).unwrap(), KvUsage { keys: 2, bytes: 7 });
    }

    #[test]
    fn sliding_window_counts_only_accepted_writes() {
        let limits = KvLimits {
            max_total_bytes: 2,
            ..KvLimits::default()
        };
        let (_dir, kv, now, id) = fixture(limits);
        assert_eq!(
            kv.set(&id, "k", "xx").unwrap_err().code,
            KvErrorCode::QuotaExceeded
        );
        assert_eq!(
            kv.set(&id, "", "x").unwrap_err().code,
            KvErrorCode::InvalidKey
        );
        for _ in 0..29 {
            kv.set(&id, "k", "v").unwrap();
        }
        assert!(!kv.delete(&id, "missing").unwrap());
        assert_eq!(
            kv.delete(&id, "k").unwrap_err().code,
            KvErrorCode::RateLimited
        );
        now.store(60_001, Ordering::SeqCst);
        assert!(kv.delete(&id, "k").unwrap());
    }

    #[test]
    fn remove_and_sweep_orphans() {
        let (dir, kv, _, keep) = fixture(KvLimits::default());
        let gone = id('b');
        let direct = id('c');
        assert_eq!(kv.sweep_orphans(&|_| false).unwrap(), 0);
        kv.set(&keep, "k", "v").unwrap();
        kv.set(&gone, "k", "v").unwrap();
        kv.set(&direct, "k", "v").unwrap();
        kv.remove_artifact(&direct).unwrap();
        kv.remove_artifact(&direct).unwrap();
        std::fs::write(dir.path().join("kv/unknown.sqlite"), b"untouched").unwrap();
        std::fs::write(dir.path().join("kv/other"), b"untouched").unwrap();
        assert_eq!(kv.sweep_orphans(&|id| id == &keep).unwrap(), 1);
        assert_eq!(kv.get(&gone, "k").unwrap(), None);
        assert_eq!(kv.get(&keep, "k").unwrap().as_deref(), Some("v"));
        assert!(dir.path().join("kv/unknown.sqlite").exists());
        assert!(dir.path().join("kv/other").exists());
    }

    #[test]
    fn newer_schema_is_refused_without_modification() {
        let (dir, kv, _, id) = fixture(KvLimits::default());
        kv.set(&id, "k", "v").unwrap();
        let path = dir.path().join("kv").join(format!("{id}.sqlite"));
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        drop(conn);
        let error = kv.get(&id, "k").unwrap_err();
        assert_eq!(
            (error.code, error.detail),
            (KvErrorCode::Corrupt, "schema_too_new")
        );
        assert_eq!(
            Connection::open(path)
                .unwrap()
                .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn corrupt_database_is_value_free() {
        let (dir, kv, _, id) = fixture(KvLimits::default());
        std::fs::create_dir(dir.path().join("kv")).unwrap();
        std::fs::write(
            dir.path().join("kv").join(format!("{id}.sqlite")),
            b"not a database",
        )
        .unwrap();
        let error = kv.get(&id, "key").unwrap_err();
        assert_eq!(error.code, KvErrorCode::Corrupt);
        assert!(!error.to_string().contains("key"));
    }

    #[cfg(unix)]
    #[test]
    fn directory_symlink_is_refused() {
        use std::os::unix::fs::symlink;
        let (dir, kv, _, id) = fixture(KvLimits::default());
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        symlink(&target, dir.path().join("kv")).unwrap();
        assert_eq!(kv.set(&id, "k", "v").unwrap_err().code, KvErrorCode::Io);
        assert_eq!(kv.get(&id, "k").unwrap_err().code, KvErrorCode::Io);
    }

    /// macOS post-merge (2026-12-07): a data dir below a symlinked ancestor (`/var -> /private/var`,
    /// every macOS temp dir) made SQLite's no-follow open refuse every KV file. Ancestors resolve
    /// once; the kv folder itself must still not be a link (`directory_symlink_is_refused`).
    #[cfg(unix)]
    #[test]
    fn a_kv_folder_below_a_symlinked_ancestor_works() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("private");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("var");
        symlink(&real, &link).unwrap();
        let kv = ArtifactKv::new(link.join("kv"), free(KvLimits::default()), Arc::new(|| 1));
        let id = id('b');
        kv.set(&id, "k", "v").unwrap();
        assert_eq!(kv.get(&id, "k").unwrap().as_deref(), Some("v"));
        assert_eq!(kv.keys(&id).unwrap(), ["k"]);
        assert!(kv.delete(&id, "k").unwrap());
        assert!(real.join("kv").join(format!("{id}.sqlite")).exists());
        kv.remove_artifact(&id).unwrap();
        assert!(!real.join("kv").join(format!("{id}.sqlite")).exists());
        assert_eq!(kv.sweep_orphans(&|_| false).unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn private_directory_and_database_modes() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, kv, _, id) = fixture(KvLimits::default());
        kv.set(&id, "k", "v").unwrap();
        let path = dir.path().join("kv");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(path.join(format!("{id}.sqlite")))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
