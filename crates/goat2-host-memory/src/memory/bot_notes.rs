//! Bot-notes unification with a shared derived BM25/FTS5 search index and
//! CJK-aware multilingual tokenization.
//!
//! Canonical note files live at `<data_dir>/memory/bots/<bot_id>/MEMORY.md` (with automatic
//! idempotent, lossless, symlink-safe migration from legacy `<data_dir>/bots/<bot_id>/MEMORY.md`)
//! and stay 100% compatible with [`crate::bot::notes`]. The derived index lives at
//! `<data_dir>/memory/.index/bot_notes.sqlite`, is delete-safe, and rebuilds
//! per-bot automatically whenever missing or whenever the authoritative file
//! revision drifts.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Mutex, MutexGuard};

use goat2_contracts::{
    BotNoteSearchHit, BotNoteSearchResult, ChannelListBotNotesResult, MemoryMatchKind,
};
use goat2_memory::MemoryError;
use goat2_memory::io::ensure_dir_no_symlinks;
use goat2_memory::paths::resolve_no_symlinks;
use goat2_memory::secrets::scan_for_secrets;
use rusqlite::{Connection, params};
use thiserror::Error;

use crate::bot::mcp::NOTES_LOCK;
use crate::bot::notes::{self, NOTES_SCAN_BYTES, WriteError};

use goat2_host_kit::sqlite_journal::maintain_sqlite;

use self::index::{
    is_corruption_error, is_db_moved_error, load_bot_rows, map_memory_err, match_kind_rank,
    open_and_init_db, query_fts_candidates, remove_sqlite_files, sync_bot_index_locked,
};
pub use self::migrate::{
    BotNotesMigrationOutcome, migrate_all_legacy_bot_notes, migrate_legacy_bot_notes,
};
use self::tokenize::normalize_lower;
pub use self::tokenize::tokenize_cjk_aware;

/// Maximum allowed length for a bot identifier.
pub const MAX_BOT_ID_LEN: usize = 128;

const INDEX_REL_DIR: &str = "memory/.index";
const INDEX_REL_PATH: &str = "memory/.index/bot_notes.sqlite";
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
const EXACT_MATCH_BONUS: i64 = 10_000;
const SQLITE_BUSY_TIMEOUT_MS: u64 = 5000;
const SQLITE_WAL_AUTOCHECKPOINT_PAGES: u32 = 1000;
const SQLITE_INCREMENTAL_VACUUM_PAGES: u32 = 256;
const BOT_NOTES_MAINTENANCE_WRITE_INTERVAL: u64 = 64;
const AUTO_VACUUM_MIGRATION_MAX_BYTES: i64 = 256 * 1024 * 1024;

/// Errors returned by unified bot-notes storage and search operations.
#[derive(Debug, Error)]
pub enum BotNotesError {
    #[error("invalid bot_id `{bot_id}`: {reason}")]
    InvalidBotId { bot_id: String, reason: String },

    #[error("symlink refused at `{path}`")]
    SymlinkRefused { path: String },

    #[error("bot notes write refused: detected secret pattern(s): {rules:?}")]
    SecretRefused { rules: Vec<String> },

    #[error("bot notes changed since expected revision")]
    Changed,

    #[error("bot notes exceed maximum size ({max_bytes} bytes)")]
    TooLarge { max_bytes: u64 },

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("memory path error: {0}")]
    Memory(#[from] MemoryError),
}

/// Validates a bot identifier strictly for safe filesystem and scope partitioning.
pub fn validate_bot_id(bot_id: &str) -> Result<(), BotNotesError> {
    if bot_id.is_empty() {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: "bot_id cannot be empty".to_owned(),
        });
    }
    if bot_id.len() > MAX_BOT_ID_LEN {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: format!("bot_id exceeds {MAX_BOT_ID_LEN} characters"),
        });
    }
    if bot_id.contains('\0') || bot_id.chars().any(char::is_control) {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: "bot_id contains NUL or control characters".to_owned(),
        });
    }
    if bot_id.contains('/') || bot_id.contains('\\') || bot_id.contains("..") {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: "bot_id contains forbidden path separator or traversal sequence".to_owned(),
        });
    }
    if bot_id.starts_with('.') || bot_id.ends_with('.') {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: "bot_id cannot start or end with '.'".to_owned(),
        });
    }
    if !bot_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: "bot_id contains invalid characters (allowed: A-Z, a-z, 0-9, '-', '_', '.')"
                .to_owned(),
        });
    }
    if goat2_memory::paths::is_windows_reserved_stem(bot_id) {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: "bot_id uses a Windows-reserved device name".to_owned(),
        });
    }
    Ok(())
}

/// Returns the canonical scope partition key for a bot: `bot:<bot_id>`.
pub fn bot_scope_key(bot_id: &str) -> String {
    format!("bot:{bot_id}")
}

/// Enforces bidirectional shared-memory isolation for a bot: returns `true` only when the bot is
/// permitted to read from or write to shared account memory (`exclude_shared_memory == false`).
pub fn bot_allows_shared_memory(exclude_shared_memory: bool) -> bool {
    !exclude_shared_memory
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
}

#[cfg(not(unix))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileCheck {
    Missing,
    Symlink,
    Regular(FileIdentity),
    Other,
}

fn inspect_file_no_follow(path: &Path) -> FileCheck {
    match std::fs::symlink_metadata(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => FileCheck::Missing,
        Err(_) => FileCheck::Other,
        Ok(meta) if goat2_memory::paths::is_symlink_or_reparse_point(&meta) => FileCheck::Symlink,
        Ok(meta) if !meta.is_file() => FileCheck::Other,
        Ok(meta) => {
            #[cfg(unix)]
            let id = {
                use std::os::unix::fs::MetadataExt;
                FileIdentity {
                    dev: meta.dev(),
                    ino: meta.ino(),
                }
            };
            #[cfg(not(unix))]
            let id = FileIdentity {
                len: meta.len(),
                modified: meta.modified().ok(),
            };
            FileCheck::Regular(id)
        }
    }
}

struct CachedIndexConn {
    conn: Connection,
    file_id: Option<FileIdentity>,
}

/// Unified bot-notes store combining canonical `<data_dir>/memory/bots/<bot_id>/MEMORY.md` files
/// (with automatic lossless migration from legacy `<data_dir>/bots/<bot_id>/MEMORY.md`) with a
/// derived, delete-safe BM25/FTS5 SQLite index at `<data_dir>/memory/.index/bot_notes.sqlite`.
pub struct UnifiedBotNotesStore {
    data_dir: PathBuf,
    index_db_path: PathBuf,
    /// Persistent SQLite connection guarded by a mutex so repeated turn-recall searches reuse
    /// one connection and its prepared-statement cache instead of reopening and running DDL on
    /// every call. Reopened automatically if the derived index file is deleted, replaced,
    /// swapped for a symlink, or damaged.
    conn: Mutex<Option<CachedIndexConn>>,
    writes_since_maintenance: AtomicU64,
}

impl UnifiedBotNotesStore {
    /// Opens (and initializes if needed) the unified bot-notes store rooted at `data_dir`.
    ///
    /// Automatically runs lossless legacy migration for any existing `<data_dir>/bots/*/MEMORY.md`.
    /// Derived SQLite initialization failures are non-fatal on open so a momentarily busy or
    /// missing derived index never blocks host memory startup; operations lazily open/rebuild
    /// the index on demand.
    pub fn open(data_dir: PathBuf) -> Result<Self, BotNotesError> {
        ensure_dir_no_symlinks(&data_dir, Path::new(INDEX_REL_DIR)).map_err(map_memory_err)?;
        let index_db_path =
            resolve_no_symlinks(&data_dir, Path::new(INDEX_REL_PATH)).map_err(map_memory_err)?;
        if let Err(err) = migrate_all_legacy_bot_notes(&data_dir) {
            tracing::warn!(%err, "deferred legacy bot-notes migration error on open");
        }
        let store = Self {
            data_dir,
            index_db_path,
            conn: Mutex::new(None),
            writes_since_maintenance: AtomicU64::new(0),
        };
        match store.open_index_db() {
            Ok(conn) => *store.lock_conn() = Some(conn),
            Err(err) => tracing::warn!(%err, "deferred derived bot-notes index initialization"),
        }
        Ok(store)
    }

    /// Returns the path of the derived SQLite index database.
    pub fn index_db_path(&self) -> &Path {
        &self.index_db_path
    }

    /// Runs [`Self::maintain`] only when writes landed since the last maintenance pass,
    /// keeping idle periodic compaction zero-I/O.
    pub fn maintain_if_dirty(&self, truncate: bool) {
        if self.writes_since_maintenance.load(AtomicOrdering::Relaxed) > 0 {
            self.maintain(truncate);
        }
    }

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls concurrent readers/writers on `SQLITE_BUSY`.
    pub fn maintain(&self, truncate: bool) {
        let mut guard = self.lock_conn();
        match inspect_file_no_follow(&self.index_db_path) {
            FileCheck::Missing | FileCheck::Symlink | FileCheck::Other => {
                *guard = None;
                return;
            }
            FileCheck::Regular(id) => {
                if guard.as_ref().is_some_and(|c| c.file_id != Some(id)) {
                    *guard = None;
                }
            }
        }
        if guard.is_none()
            && let Ok(cached) = self.open_index_db()
        {
            *guard = Some(cached);
        }
        if let Some(cached) = guard.as_ref() {
            maintain_sqlite(&cached.conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
            self.writes_since_maintenance
                .store(0, AtomicOrdering::Relaxed);
        }
    }

    fn maybe_maintain_locked(&self, conn: &Connection) {
        let prev = self
            .writes_since_maintenance
            .fetch_add(1, AtomicOrdering::Relaxed);
        if prev + 1 >= BOT_NOTES_MAINTENANCE_WRITE_INTERVAL {
            maintain_sqlite(conn, SQLITE_INCREMENTAL_VACUUM_PAGES, false);
            self.writes_since_maintenance
                .store(0, AtomicOrdering::Relaxed);
        }
    }

    fn lock_conn(&self) -> MutexGuard<'_, Option<CachedIndexConn>> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs `f` against the cached derived SQLite connection, transparently reopening when the
    /// index file was deleted, atomically replaced (`SQLITE_READONLY_DBMOVED`), swapped for a
    /// symlink, or corrupted.
    fn with_index_conn<T>(
        &self,
        f: impl FnMut(&mut Connection) -> Result<T, BotNotesError>,
    ) -> Result<T, BotNotesError> {
        let guard = self.lock_conn();
        self.with_index_conn_locked(guard, f)
    }

    fn with_index_conn_locked<T>(
        &self,
        mut guard: MutexGuard<'_, Option<CachedIndexConn>>,
        mut f: impl FnMut(&mut Connection) -> Result<T, BotNotesError>,
    ) -> Result<T, BotNotesError> {
        if let Some(cached) = guard.as_ref() {
            let still_same_file = matches!(
                inspect_file_no_follow(&self.index_db_path),
                FileCheck::Regular(id) if cached.file_id == Some(id)
            );
            if !still_same_file {
                *guard = None;
            }
        }
        if guard.is_none() {
            *guard = Some(self.open_index_db()?);
        }
        let result = f(&mut guard.as_mut().expect("connection initialized").conn);
        match result {
            Err(err) if is_db_moved_error(&err) => {
                *guard = None;
                *guard = Some(self.open_index_db()?);
                f(&mut guard.as_mut().expect("connection reopened").conn)
            }
            Err(err) if is_corruption_error(&err) => {
                *guard = None;
                ensure_dir_no_symlinks(&self.data_dir, Path::new(INDEX_REL_DIR))
                    .map_err(map_memory_err)?;
                let db_path = resolve_no_symlinks(&self.data_dir, Path::new(INDEX_REL_PATH))
                    .map_err(map_memory_err)?;
                remove_sqlite_files(&db_path);
                *guard = Some(self.open_index_db()?);
                f(&mut guard.as_mut().expect("connection reopened").conn)
            }
            other => other,
        }
    }

    fn resolve_notes_path(&self, bot_id: &str) -> Result<PathBuf, BotNotesError> {
        validate_bot_id(bot_id)?;
        migrate_legacy_bot_notes(&self.data_dir, bot_id)?;
        let rel = Path::new("memory")
            .join("bots")
            .join(bot_id)
            .join("MEMORY.md");
        let resolved = resolve_no_symlinks(&self.data_dir, &rel).map_err(map_memory_err)?;
        debug_assert_eq!(resolved, notes::v2_notes_path(&self.data_dir, bot_id));
        Ok(resolved)
    }

    fn open_index_db(&self) -> Result<CachedIndexConn, BotNotesError> {
        ensure_dir_no_symlinks(&self.data_dir, Path::new(INDEX_REL_DIR)).map_err(map_memory_err)?;
        let db_path = resolve_no_symlinks(&self.data_dir, Path::new(INDEX_REL_PATH))
            .map_err(map_memory_err)?;

        let conn = match open_and_init_db(&db_path) {
            Ok(conn) => conn,
            Err(err) if is_corruption_error(&err) => {
                remove_sqlite_files(&db_path);
                open_and_init_db(&db_path)?
            }
            Err(err) => return Err(err),
        };
        let file_id = match inspect_file_no_follow(&db_path) {
            FileCheck::Regular(id) => Some(id),
            _ => None,
        };
        Ok(CachedIndexConn { conn, file_id })
    }

    /// Lists a bot's authoritative notes and synchronizes its derived index partition if the
    /// revision has drifted or the index database was removed.
    pub fn list_bot_notes(&self, bot_id: &str) -> Result<ChannelListBotNotesResult, BotNotesError> {
        validate_bot_id(bot_id)?;
        let path = self.resolve_notes_path(bot_id)?;
        ensure_dir_no_symlinks(
            &self.data_dir,
            &Path::new("memory").join("bots").join(bot_id),
        )
        .map_err(map_memory_err)?;
        let listed = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            notes::list(&path)?
        };
        self.with_index_conn(|conn| {
            if sync_bot_index_locked(conn, bot_id, &listed)? {
                self.maybe_maintain_locked(conn);
            }
            Ok(())
        })?;
        Ok(listed)
    }

    /// Atomically replaces a bot's authoritative notes file with optimistic concurrency and secret
    /// scanning, then re-indexes only `bot_id`'s active (non-superseded) notes.
    pub fn write_bot_notes(
        &self,
        bot_id: &str,
        text: &str,
        expected_revision: Option<&str>,
    ) -> Result<ChannelListBotNotesResult, BotNotesError> {
        validate_bot_id(bot_id)?;
        if let Err(rules) = scan_for_secrets(text) {
            return Err(BotNotesError::SecretRefused { rules });
        }

        let path = self.resolve_notes_path(bot_id)?;
        ensure_dir_no_symlinks(
            &self.data_dir,
            &Path::new("memory").join("bots").join(bot_id),
        )
        .map_err(map_memory_err)?;
        let listed = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            notes::write(&path, text, expected_revision).map_err(|err| match err {
                WriteError::Changed => BotNotesError::Changed,
                WriteError::TooLarge => BotNotesError::TooLarge {
                    max_bytes: NOTES_SCAN_BYTES,
                },
                WriteError::Io(io_err) => BotNotesError::Io(io_err),
            })?;
            notes::list(&path)?
        };

        self.with_index_conn(|conn| {
            if sync_bot_index_locked(conn, bot_id, &listed)? {
                self.maybe_maintain_locked(conn);
            }
            Ok(())
        })?;
        Ok(listed)
    }

    /// Searches a single bot's active notes using exact substring matching, CJK-tokenized BM25,
    /// and FTS5 trigram candidate boosting with strict `(bot_id, scope)` isolation.
    pub fn search_bot_notes(
        &self,
        bot_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<BotNoteSearchResult, BotNotesError> {
        validate_bot_id(bot_id)?;
        let scope = bot_scope_key(bot_id);

        let path = self.resolve_notes_path(bot_id)?;
        ensure_dir_no_symlinks(
            &self.data_dir,
            &Path::new("memory").join("bots").join(bot_id),
        )
        .map_err(map_memory_err)?;
        let listed = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            notes::list(&path)?
        };

        let total_notes = listed.notes.len() as u32;
        let active_notes = listed
            .notes
            .iter()
            .filter(|note| note.replaced_by.is_none())
            .count() as u32;

        let trimmed_query = query.trim();
        let norm_query = normalize_lower(trimmed_query);
        let query_tokens = tokenize_cjk_aware(trimmed_query);

        let (rows, fts_ranks) = self.with_index_conn(|conn| {
            if sync_bot_index_locked(conn, bot_id, &listed)? {
                self.maybe_maintain_locked(conn);
            }
            if trimmed_query.is_empty() || limit == 0 || active_notes == 0 {
                return Ok((Vec::new(), HashMap::new()));
            }
            let rows = load_bot_rows(conn, bot_id, &scope)?;
            if rows.is_empty() {
                return Ok((rows, HashMap::new()));
            }
            let fts_ranks = query_fts_candidates(conn, bot_id, &scope, &norm_query, &query_tokens);
            Ok((rows, fts_ranks))
        })?;

        if trimmed_query.is_empty() || limit == 0 || active_notes == 0 || rows.is_empty() {
            return Ok(BotNoteSearchResult {
                bot_id: bot_id.to_owned(),
                query: query.to_owned(),
                hits: Vec::new(),
                total_notes,
                active_notes,
                revision: listed.revision,
                incomplete: listed.truncated,
            });
        }

        let unique_query_terms: Vec<String> = {
            let mut seen = BTreeSet::new();
            let mut terms = Vec::new();
            for tok in &query_tokens {
                if seen.insert(tok.clone()) {
                    terms.push(tok.clone());
                }
            }
            terms
        };

        let doc_count = rows.len() as f64;
        let mut doc_term_freqs: Vec<(HashMap<&str, usize>, f64)> = Vec::with_capacity(rows.len());
        let mut doc_freqs: HashMap<&str, usize> = HashMap::new();
        let mut total_dl = 0.0_f64;

        for row in &rows {
            let mut tf: HashMap<&str, usize> = HashMap::new();
            let mut dl = 0usize;
            for tok in row.tokens.split_whitespace() {
                *tf.entry(tok).or_insert(0) += 1;
                dl += 1;
            }
            for &term in tf.keys() {
                *doc_freqs.entry(term).or_insert(0) += 1;
            }
            let dl_f = dl as f64;
            total_dl += dl_f;
            doc_term_freqs.push((tf, dl_f));
        }
        let avgdl = (total_dl / doc_count).max(1.0);

        let mut hits: Vec<BotNoteSearchHit> = Vec::new();
        for (row, (tf_map, dl)) in rows.iter().zip(doc_term_freqs.iter()) {
            let norm_text = normalize_lower(&row.text);
            let is_exact = !norm_query.is_empty() && norm_text.contains(&norm_query);

            let mut bm25 = 0.0_f64;
            for qterm in &unique_query_terms {
                let Some(&tf_raw) = tf_map.get(qterm.as_str()) else {
                    continue;
                };
                let tf = tf_raw as f64;
                let df = doc_freqs.get(qterm.as_str()).copied().unwrap_or(0) as f64;
                let idf = ((doc_count - df + 0.5) / (df + 0.5) + 1.0).ln();
                let denom = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * (*dl / avgdl));
                bm25 += idf * (tf * (BM25_K1 + 1.0)) / denom;
            }

            let fts_boost = fts_ranks
                .get(&row.note_index)
                .map_or(0.0, |rank| 0.5 + ((-*rank).clamp(0.0, 20.0) * 0.1));

            if !is_exact && bm25 <= 0.0 && fts_boost <= 0.0 {
                continue;
            }

            let match_kind = if is_exact {
                MemoryMatchKind::Exact
            } else {
                MemoryMatchKind::Fts
            };
            let exact_score = if is_exact { EXACT_MATCH_BONUS } else { 0 };
            let bm25_score = (bm25 * 1_000.0).round() as i64;
            let fts_score = (fts_boost * 250.0).round() as i64;
            let score = (exact_score + bm25_score + fts_score).max(1);

            hits.push(BotNoteSearchHit {
                bot_id: bot_id.to_owned(),
                scope: scope.clone(),
                note_index: row.note_index,
                date: row.date.clone(),
                text: row.text.clone(),
                score,
                match_kind,
                revision: listed.revision.clone(),
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| match_kind_rank(b.match_kind).cmp(&match_kind_rank(a.match_kind)))
                .then_with(|| b.note_index.cmp(&a.note_index))
        });
        hits.truncate(limit);

        Ok(BotNoteSearchResult {
            bot_id: bot_id.to_owned(),
            query: query.to_owned(),
            hits,
            total_notes,
            active_notes,
            revision: listed.revision,
            incomplete: listed.truncated,
        })
    }

    /// Removes a single bot's derived index entries without affecting any other bot.
    pub fn remove_bot_index(&self, bot_id: &str) -> Result<(), BotNotesError> {
        validate_bot_id(bot_id)?;
        let mut guard = self.lock_conn();
        if matches!(
            inspect_file_no_follow(&self.index_db_path),
            FileCheck::Missing
        ) {
            *guard = None;
            return Ok(());
        }
        self.with_index_conn_locked(guard, |conn| {
            let tx = conn.transaction()?;
            tx.prepare_cached("DELETE FROM bot_note_fts WHERE bot_id = ?1")?
                .execute(params![bot_id])?;
            tx.prepare_cached("DELETE FROM bot_note_rows WHERE bot_id = ?1")?
                .execute(params![bot_id])?;
            tx.prepare_cached("DELETE FROM bot_note_meta WHERE bot_id = ?1")?
                .execute(params![bot_id])?;
            tx.commit()?;
            self.maybe_maintain_locked(conn);
            Ok(())
        })
    }
}

mod index;
mod migrate;
mod tokenize;

#[cfg(test)]
mod tests;
