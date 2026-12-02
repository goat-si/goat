//! Bot-notes unification with a shared derived BM25/FTS5 search index and
//! CJK-aware multilingual tokenization.
//!
//! Canonical authoritative note files live at `<data_dir>/memory/bots/<bot_id>/MEMORY.md`
//! with backward-compatible read fallback from legacy `<data_dir>/bots/<bot_id>/MEMORY.md`,
//! staying 100% compatible with [`crate::bot::notes`]. The derived index lives at
//! `<data_dir>/memory/.index/bot_notes.sqlite`, is delete-safe, and rebuilds
//! per-bot automatically whenever missing or whenever the authoritative file
//! revision drifts.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use goat2_contracts::{
    BotNoteSearchHit, BotNoteSearchResult, ChannelListBotNotesResult, MemoryMatchKind,
};
use goat2_memory::MemoryError;
use goat2_memory::io::ensure_dir_no_symlinks;
use goat2_memory::paths::resolve_no_symlinks;
use goat2_memory::search::strip_hangul_suffix;
use goat2_memory::secrets::scan_for_secrets;
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;
use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;

use crate::bot::mcp::NOTES_LOCK;
use crate::bot::notes::{self, NOTES_MATCHED_CHARS, NOTES_SCAN_BYTES, WriteError};

/// Maximum allowed length for a bot identifier.
pub const MAX_BOT_ID_LEN: usize = 128;

const INDEX_REL_DIR: &str = "memory/.index";
const INDEX_REL_PATH: &str = "memory/.index/bot_notes.sqlite";
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
const EXACT_MATCH_BONUS: i64 = 10_000;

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
    if bot_id.starts_with('.') {
        return Err(BotNotesError::InvalidBotId {
            bot_id: bot_id.to_owned(),
            reason: "bot_id cannot start with '.'".to_owned(),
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
    Ok(())
}

/// Returns the canonical scope partition key for a bot: `bot:<bot_id>`.
pub fn bot_scope_key(bot_id: &str) -> String {
    format!("bot:{bot_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptRun {
    Word,
    Hangul,
    CjkIdeograph,
    Hiragana,
    Katakana,
}

#[inline]
fn is_hangul_syllable(c: char) -> bool {
    (0xAC00..=0xD7A3).contains(&(c as u32))
}

#[inline]
fn is_cjk_ideograph(c: char) -> bool {
    let cp = c as u32;
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
}

#[inline]
fn is_hiragana(c: char) -> bool {
    (0x3040..=0x309F).contains(&(c as u32))
}

#[inline]
fn is_katakana(c: char) -> bool {
    let cp = c as u32;
    (0x30A0..=0x30FF).contains(&cp) || (0x31F0..=0x31FF).contains(&cp)
}

#[inline]
fn is_word_char(c: char) -> bool {
    c == '_'
        || c.is_ascii_alphanumeric()
        || matches!(
            get_general_category(c),
            Gc::UppercaseLetter
                | Gc::LowercaseLetter
                | Gc::TitlecaseLetter
                | Gc::ModifierLetter
                | Gc::OtherLetter
                | Gc::DecimalNumber
                | Gc::LetterNumber
                | Gc::OtherNumber
        )
}

fn classify_char(c: char) -> Option<ScriptRun> {
    if is_hangul_syllable(c) {
        Some(ScriptRun::Hangul)
    } else if is_cjk_ideograph(c) {
        Some(ScriptRun::CjkIdeograph)
    } else if is_hiragana(c) {
        Some(ScriptRun::Hiragana)
    } else if is_katakana(c) {
        Some(ScriptRun::Katakana)
    } else if is_word_char(c) {
        Some(ScriptRun::Word)
    } else {
        None
    }
}

fn normalize_lower(text: &str) -> String {
    text.nfkc()
        .collect::<String>()
        .to_lowercase()
        .nfc()
        .collect()
}

fn flush_script_run(kind: ScriptRun, buf: &str, out: &mut Vec<String>) {
    if buf.is_empty() {
        return;
    }
    match kind {
        ScriptRun::Word => {
            out.push(buf.to_owned());
        }
        ScriptRun::Hangul => {
            let stemmed = strip_hangul_suffix(buf);
            out.push(stemmed.clone());
            if buf != stemmed {
                out.push(buf.to_owned());
            }
            let chars: Vec<char> = stemmed.chars().collect();
            if chars.len() >= 2 {
                for pair in chars.windows(2) {
                    let bigram: String = pair.iter().collect();
                    if bigram != stemmed && bigram != buf {
                        out.push(bigram);
                    }
                }
            }
        }
        ScriptRun::CjkIdeograph | ScriptRun::Hiragana | ScriptRun::Katakana => {
            let chars: Vec<char> = buf.chars().collect();
            if chars.len() == 1 {
                out.push(buf.to_owned());
            } else {
                for pair in chars.windows(2) {
                    out.push(pair.iter().collect());
                }
            }
        }
    }
}

/// Tokenizes text with Unicode NFKC/NFC normalization, lowercasing, Latin/alphanumeric word
/// splitting, Korean Hangul particle/honorific stripping + compound bigrams, and CJK/Hiragana/
/// Katakana contiguous character bigrams (with unigrams for 1-character runs).
pub fn tokenize_cjk_aware(text: &str) -> Vec<String> {
    let normalized = normalize_lower(text);
    let mut out = Vec::new();
    let mut current_kind: Option<ScriptRun> = None;
    let mut buf = String::new();

    for ch in normalized.chars() {
        match classify_char(ch) {
            Some(kind) => {
                if current_kind == Some(kind) {
                    buf.push(ch);
                } else {
                    if let Some(prev) = current_kind {
                        flush_script_run(prev, &buf, &mut out);
                        buf.clear();
                    }
                    current_kind = Some(kind);
                    buf.push(ch);
                }
            }
            None => {
                if let Some(prev) = current_kind.take() {
                    flush_script_run(prev, &buf, &mut out);
                    buf.clear();
                }
            }
        }
    }

    if let Some(prev) = current_kind {
        flush_script_run(prev, &buf, &mut out);
    }

    out
}

#[derive(Debug)]
struct IndexedNoteRow {
    note_index: u32,
    date: Option<String>,
    text: String,
    tokens: String,
}

/// Unified bot-notes store combining canonical `<data_dir>/memory/bots/<bot_id>/MEMORY.md` files
/// (with backward-compatible read fallback from `<data_dir>/bots/<bot_id>/MEMORY.md`) and a
/// derived, delete-safe BM25/FTS5 SQLite index at `<data_dir>/memory/.index/bot_notes.sqlite`.
pub struct UnifiedBotNotesStore {
    data_dir: PathBuf,
    index_db_path: PathBuf,
    lock: Mutex<()>,
}

impl UnifiedBotNotesStore {
    /// Opens (and initializes if needed) the unified bot-notes store rooted at `data_dir`.
    ///
    /// Derived SQLite initialization failures are non-fatal on open so a momentarily busy or
    /// missing derived index never blocks host memory startup; operations lazily open/rebuild
    /// the index on demand.
    pub fn open(data_dir: PathBuf) -> Result<Self, BotNotesError> {
        ensure_dir_no_symlinks(&data_dir, Path::new(INDEX_REL_DIR)).map_err(map_memory_err)?;
        let index_db_path =
            resolve_no_symlinks(&data_dir, Path::new(INDEX_REL_PATH)).map_err(map_memory_err)?;
        let store = Self {
            data_dir,
            index_db_path,
            lock: Mutex::new(()),
        };
        if let Err(err) = store.open_index_db() {
            tracing::warn!(%err, "deferred derived bot-notes index initialization");
        }
        Ok(store)
    }

    /// Returns the path of the derived SQLite index database.
    pub fn index_db_path(&self) -> &Path {
        &self.index_db_path
    }

    fn lock_store(&self) -> MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Resolves the canonical authoritative notes path (`<data_dir>/memory/bots/<bot_id>/MEMORY.md`).
    pub fn canonical_notes_path(&self, bot_id: &str) -> Result<PathBuf, BotNotesError> {
        validate_bot_id(bot_id)?;
        let rel = Path::new("memory")
            .join("bots")
            .join(bot_id)
            .join("MEMORY.md");
        let resolved = resolve_no_symlinks(&self.data_dir, &rel).map_err(map_memory_err)?;
        debug_assert_eq!(resolved, notes::notes_path(&self.data_dir, bot_id));
        Ok(resolved)
    }

    /// Resolves the legacy notes path (`<data_dir>/bots/<bot_id>/MEMORY.md`) used as a read
    /// fallback when the canonical path does not yet exist.
    pub fn legacy_notes_path(&self, bot_id: &str) -> Result<PathBuf, BotNotesError> {
        validate_bot_id(bot_id)?;
        let rel = Path::new("bots").join(bot_id).join("MEMORY.md");
        let resolved = resolve_no_symlinks(&self.data_dir, &rel).map_err(map_memory_err)?;
        debug_assert_eq!(resolved, notes::legacy_notes_path(&self.data_dir, bot_id));
        Ok(resolved)
    }

    /// Resolves the active path to read for `bot_id`: prefers canonical
    /// `memory/bots/<bot_id>/MEMORY.md`, falling back to legacy `bots/<bot_id>/MEMORY.md` when
    /// the canonical file does not yet exist. Refuses symlinks on either path.
    fn resolve_read_path(&self, bot_id: &str) -> Result<PathBuf, BotNotesError> {
        let canonical = self.canonical_notes_path(bot_id)?;
        match fs::symlink_metadata(&canonical) {
            Ok(_) => Ok(canonical),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let legacy = self.legacy_notes_path(bot_id)?;
                match fs::symlink_metadata(&legacy) {
                    Ok(_) => Ok(legacy),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(canonical),
                    Err(e) => Err(BotNotesError::Io(e)),
                }
            }
            Err(err) => Err(BotNotesError::Io(err)),
        }
    }

    fn ensure_canonical_notes_dir(&self, bot_id: &str) -> Result<(), BotNotesError> {
        let rel_dir = Path::new("memory").join("bots").join(bot_id);
        ensure_dir_no_symlinks(&self.data_dir, &rel_dir).map_err(map_memory_err)?;
        Ok(())
    }

    fn open_index_db(&self) -> Result<Connection, BotNotesError> {
        ensure_dir_no_symlinks(&self.data_dir, Path::new(INDEX_REL_DIR)).map_err(map_memory_err)?;
        let db_path = resolve_no_symlinks(&self.data_dir, Path::new(INDEX_REL_PATH))
            .map_err(map_memory_err)?;

        match open_and_init_db(&db_path) {
            Ok(conn) => Ok(conn),
            Err(err) if is_corruption_error(&err) => {
                remove_sqlite_files(&db_path);
                open_and_init_db(&db_path)
            }
            Err(err) => Err(err),
        }
    }

    /// Lists a bot's authoritative notes (falling back to legacy `bots/<bot_id>/MEMORY.md` when
    /// canonical does not exist) and synchronizes its derived index partition if the revision has
    /// drifted or the index database was removed.
    pub fn list_bot_notes(&self, bot_id: &str) -> Result<ChannelListBotNotesResult, BotNotesError> {
        validate_bot_id(bot_id)?;
        let listed = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let path = self.resolve_read_path(bot_id)?;
            notes::list(&path)?
        };
        let _guard = self.lock_store();
        let mut conn = self.open_index_db()?;
        sync_bot_index_locked(&mut conn, bot_id, &listed)?;
        Ok(listed)
    }

    /// Atomically replaces a bot's authoritative notes file at the canonical path
    /// `memory/bots/<bot_id>/MEMORY.md` with optimistic concurrency (validating against the
    /// legacy path when migrating) and secret scanning, then re-indexes only `bot_id`'s active
    /// (non-superseded) notes.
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

        let canonical = self.canonical_notes_path(bot_id)?;
        let listed = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let read_path = self.resolve_read_path(bot_id)?;
            self.ensure_canonical_notes_dir(bot_id)?;
            notes::write_from(&read_path, &canonical, text, expected_revision).map_err(|err| {
                match err {
                    WriteError::Changed => BotNotesError::Changed,
                    WriteError::TooLarge => BotNotesError::TooLarge {
                        max_bytes: NOTES_SCAN_BYTES,
                    },
                    WriteError::Io(io_err) => BotNotesError::Io(io_err),
                }
            })?;
            notes::list(&canonical)?
        };

        let _guard = self.lock_store();
        let mut conn = self.open_index_db()?;
        sync_bot_index_locked(&mut conn, bot_id, &listed)?;
        Ok(listed)
    }

    /// Appends or replaces a single standing note for `bot_id`, refusing secrets, migrating any
    /// legacy `bots/<bot_id>/MEMORY.md` content seamlessly into canonical
    /// `memory/bots/<bot_id>/MEMORY.md`, and refreshing the derived BM25/FTS5 CJK index.
    pub fn append_bot_note(
        &self,
        bot_id: &str,
        note: &str,
        day: &str,
        source: Option<&str>,
        replaces: Option<&str>,
    ) -> Result<notes::Saved, BotNotesError> {
        validate_bot_id(bot_id)?;
        if let Err(rules) = scan_for_secrets(note) {
            return Err(BotNotesError::SecretRefused { rules });
        }

        let canonical = self.canonical_notes_path(bot_id)?;
        let (saved, listed) = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let read_path = self.resolve_read_path(bot_id)?;
            self.ensure_canonical_notes_dir(bot_id)?;
            let saved = notes::append_from(&read_path, &canonical, note, day, source, replaces)?;
            let listed = if matches!(saved, notes::Saved::Wrote { .. }) {
                Some(notes::list(&canonical)?)
            } else {
                None
            };
            (saved, listed)
        };

        if let Some(listed) = listed {
            let _guard = self.lock_store();
            let mut conn = self.open_index_db()?;
            sync_bot_index_locked(&mut conn, bot_id, &listed)?;
        }
        Ok(saved)
    }

    /// Builds a bot-brief / `bot.notes_read` [`notes::NotesSnapshot`] from canonical
    /// `memory/bots/<bot_id>/MEMORY.md` (with legacy fallback), preserving standing/matched UTF-16
    /// budgets and augmenting older-note recall with the unified CJK/BM25/FTS5 index when `query`
    /// is non-empty.
    pub fn snapshot_bot_notes(
        &self,
        bot_id: &str,
        query: &str,
    ) -> Result<notes::NotesSnapshot, BotNotesError> {
        validate_bot_id(bot_id)?;
        let (mut snap, listed, parsed_lines) = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let read_path = self.resolve_read_path(bot_id)?;
            notes::snapshot_and_list(&read_path, query)?
        };

        let trimmed_query = query.trim();
        let active_count = parsed_lines
            .iter()
            .filter(|line| line.replaced_by.is_none())
            .count();

        let _guard = self.lock_store();
        match self.open_index_db() {
            Ok(mut conn) => {
                if let Err(err) = sync_bot_index_locked(&mut conn, bot_id, &listed) {
                    tracing::warn!(bot = bot_id, %err, "failed to refresh derived bot-notes index during snapshot");
                    return Ok(snap);
                }
                if !trimmed_query.is_empty() && active_count > 0 {
                    let standing_count = snap.standing.lines().filter(|l| !l.is_empty()).count();
                    if standing_count < active_count
                        && let Ok(search_res) =
                            search_bot_notes_locked(&conn, bot_id, &listed, trimmed_query, 64)
                    {
                        merge_cjk_search_hits_into_snapshot(
                            &mut snap,
                            &parsed_lines,
                            &search_res.hits,
                        );
                    }
                }
            }
            Err(err) => {
                tracing::warn!(bot = bot_id, %err, "derived bot-notes index unavailable during snapshot; using markdown fallback");
            }
        }
        Ok(snap)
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
        let listed = {
            let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let path = self.resolve_read_path(bot_id)?;
            notes::list(&path)?
        };
        let _guard = self.lock_store();
        let mut conn = self.open_index_db()?;
        sync_bot_index_locked(&mut conn, bot_id, &listed)?;
        search_bot_notes_locked(&conn, bot_id, &listed, query, limit)
    }

    /// Removes a single bot's derived index entries without affecting any other bot.
    pub fn remove_bot_index(&self, bot_id: &str) -> Result<(), BotNotesError> {
        validate_bot_id(bot_id)?;
        let _guard = self.lock_store();
        if !self.index_db_path.exists() {
            return Ok(());
        }
        let mut conn = self.open_index_db()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM bot_note_fts WHERE bot_id = ?1",
            params![bot_id],
        )?;
        tx.execute(
            "DELETE FROM bot_note_rows WHERE bot_id = ?1",
            params![bot_id],
        )?;
        tx.execute(
            "DELETE FROM bot_note_meta WHERE bot_id = ?1",
            params![bot_id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn search_bot_notes_locked(
    conn: &Connection,
    bot_id: &str,
    listed: &ChannelListBotNotesResult,
    query: &str,
    limit: usize,
) -> Result<BotNoteSearchResult, BotNotesError> {
    let scope = bot_scope_key(bot_id);
    let total_notes = listed.notes.len() as u32;
    let active_notes = listed
        .notes
        .iter()
        .filter(|note| note.replaced_by.is_none())
        .count() as u32;

    let trimmed_query = query.trim();
    if trimmed_query.is_empty() || limit == 0 || active_notes == 0 {
        return Ok(BotNoteSearchResult {
            bot_id: bot_id.to_owned(),
            query: query.to_owned(),
            hits: Vec::new(),
            total_notes,
            active_notes,
            revision: listed.revision.clone(),
            incomplete: listed.truncated,
        });
    }

    let rows = load_bot_rows(conn, bot_id, &scope)?;
    if rows.is_empty() {
        return Ok(BotNoteSearchResult {
            bot_id: bot_id.to_owned(),
            query: query.to_owned(),
            hits: Vec::new(),
            total_notes,
            active_notes,
            revision: listed.revision.clone(),
            incomplete: listed.truncated,
        });
    }

    let norm_query = normalize_lower(trimmed_query);
    let query_tokens = tokenize_cjk_aware(trimmed_query);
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

    let fts_ranks = query_fts_candidates(conn, bot_id, &scope, &norm_query, &query_tokens);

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
        revision: listed.revision.clone(),
        incomplete: listed.truncated,
    })
}

fn merge_cjk_search_hits_into_snapshot(
    snap: &mut notes::NotesSnapshot,
    parsed_lines: &[notes::NoteLine],
    hits: &[BotNoteSearchHit],
) {
    if hits.is_empty() {
        return;
    }
    let standing_raws: BTreeSet<&str> = snap
        .standing
        .lines()
        .filter(|line| !line.is_empty())
        .collect();
    let existing_matched_raws: BTreeSet<&str> = snap
        .matched
        .lines()
        .filter(|line| !line.is_empty())
        .collect();

    let mut matched_indices: BTreeSet<usize> = BTreeSet::new();
    let mut used_units = 0usize;
    for line in parsed_lines {
        if line.replaced_by.is_none() && existing_matched_raws.contains(line.raw.as_str()) {
            matched_indices.insert(line.index);
            used_units = used_units.saturating_add(line.raw.encode_utf16().count() + 1);
        }
    }

    let mut room = NOTES_MATCHED_CHARS.saturating_sub(used_units);
    let mut added = false;
    for hit in hits {
        let Some(line) = parsed_lines.get(hit.note_index as usize) else {
            continue;
        };
        if line.replaced_by.is_some()
            || standing_raws.contains(line.raw.as_str())
            || matched_indices.contains(&line.index)
        {
            continue;
        }
        let cost = line.raw.encode_utf16().count() + 1;
        if cost > room {
            continue;
        }
        matched_indices.insert(line.index);
        room -= cost;
        added = true;
    }

    if added {
        snap.matched = matched_indices
            .into_iter()
            .filter_map(|idx| parsed_lines.get(idx).map(|l| l.raw.as_str()))
            .collect::<Vec<_>>()
            .join("\n");
    }
}

fn match_kind_rank(kind: MemoryMatchKind) -> u8 {
    match kind {
        MemoryMatchKind::Exact => 2,
        MemoryMatchKind::Fts => 1,
    }
}

fn map_memory_err(err: MemoryError) -> BotNotesError {
    match err {
        MemoryError::SymlinkRefused { path } => BotNotesError::SymlinkRefused { path },
        other => BotNotesError::Memory(other),
    }
}

fn is_corruption_error(err: &BotNotesError) -> bool {
    let BotNotesError::Sqlite(sql_err) = err else {
        return false;
    };
    match sql_err {
        rusqlite::Error::SqliteFailure(code, _) => matches!(
            code.code,
            rusqlite::ErrorCode::DatabaseCorrupt
                | rusqlite::ErrorCode::NotADatabase
                | rusqlite::ErrorCode::SchemaChanged
        ),
        _ => false,
    }
}

fn remove_sqlite_files(db_path: &Path) {
    let base = db_path.as_os_str();
    for suffix in ["", "-wal", "-shm"] {
        let mut target = base.to_os_string();
        target.push(suffix);
        let _ = fs::remove_file(PathBuf::from(target));
    }
}

fn open_and_init_db(db_path: &Path) -> Result<Connection, BotNotesError> {
    let conn = Connection::open(db_path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS bot_note_meta (
            bot_id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            revision TEXT,
            total_notes INTEGER NOT NULL,
            active_notes INTEGER NOT NULL,
            updated_at TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS bot_note_rows (
            bot_id TEXT NOT NULL,
            scope TEXT NOT NULL,
            note_index INTEGER NOT NULL,
            date TEXT,
            text TEXT NOT NULL,
            tokens TEXT NOT NULL,
            PRIMARY KEY (bot_id, note_index)
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS bot_note_fts USING fts5(
            bot_id UNINDEXED,
            scope UNINDEXED,
            note_index UNINDEXED,
            text,
            tokens,
            tokenize = 'trigram'
         );",
    )?;
    Ok(conn)
}

fn sync_bot_index_locked(
    conn: &mut Connection,
    bot_id: &str,
    listed: &ChannelListBotNotesResult,
) -> Result<(), BotNotesError> {
    let scope = bot_scope_key(bot_id);
    let total_notes = listed.notes.len() as i64;
    let active_notes = listed
        .notes
        .iter()
        .filter(|note| note.replaced_by.is_none())
        .count() as i64;

    let existing: Option<(Option<String>, i64, i64)> = conn
        .query_row(
            "SELECT revision, total_notes, active_notes
             FROM bot_note_meta
             WHERE bot_id = ?1 AND scope = ?2",
            params![bot_id, scope],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;

    if let Some((rev, total, active)) = existing
        && rev == listed.revision
        && total == total_notes
        && active == active_notes
    {
        return Ok(());
    }

    let now = crate::util::now_rfc3339();
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM bot_note_fts WHERE bot_id = ?1",
        params![bot_id],
    )?;
    tx.execute(
        "DELETE FROM bot_note_rows WHERE bot_id = ?1",
        params![bot_id],
    )?;

    for note in listed
        .notes
        .iter()
        .filter(|note| note.replaced_by.is_none())
    {
        let tokens = tokenize_cjk_aware(&note.text).join(" ");
        let note_index = i64::from(note.index);
        tx.execute(
            "INSERT INTO bot_note_rows (bot_id, scope, note_index, date, text, tokens)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![bot_id, scope, note_index, note.date, note.text, tokens],
        )?;
        tx.execute(
            "INSERT INTO bot_note_fts (bot_id, scope, note_index, text, tokens)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![bot_id, scope, note_index, note.text, tokens],
        )?;
    }

    tx.execute(
        "INSERT INTO bot_note_meta (bot_id, scope, revision, total_notes, active_notes, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(bot_id) DO UPDATE SET
            scope = excluded.scope,
            revision = excluded.revision,
            total_notes = excluded.total_notes,
            active_notes = excluded.active_notes,
            updated_at = excluded.updated_at",
        params![
            bot_id,
            scope,
            listed.revision,
            total_notes,
            active_notes,
            now
        ],
    )?;

    tx.commit()?;
    Ok(())
}

fn load_bot_rows(
    conn: &Connection,
    bot_id: &str,
    scope: &str,
) -> Result<Vec<IndexedNoteRow>, BotNotesError> {
    let mut stmt = conn.prepare(
        "SELECT note_index, date, text, tokens
         FROM bot_note_rows
         WHERE bot_id = ?1 AND scope = ?2
         ORDER BY note_index ASC",
    )?;
    let rows = stmt
        .query_map(params![bot_id, scope], |row| {
            let idx: i64 = row.get(0)?;
            Ok(IndexedNoteRow {
                note_index: u32::try_from(idx).unwrap_or(0),
                date: row.get(1)?,
                text: row.get(2)?,
                tokens: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn build_fts_query(raw_lower: &str, query_tokens: &[String]) -> Option<String> {
    let mut terms = BTreeSet::new();
    if raw_lower.chars().count() >= 3 {
        terms.insert(raw_lower.to_owned());
    }
    for tok in query_tokens {
        if tok.chars().count() >= 3 {
            terms.insert(tok.clone());
        }
    }
    if terms.is_empty() {
        return None;
    }
    let expr = terms
        .into_iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    Some(expr)
}

fn query_fts_candidates(
    conn: &Connection,
    bot_id: &str,
    scope: &str,
    raw_lower: &str,
    query_tokens: &[String],
) -> HashMap<u32, f64> {
    let Some(fts_expr) = build_fts_query(raw_lower, query_tokens) else {
        return HashMap::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT note_index, bm25(bot_note_fts) AS rank
         FROM bot_note_fts
         WHERE bot_note_fts MATCH ?1 AND bot_id = ?2 AND scope = ?3
         ORDER BY rank ASC
         LIMIT 128",
    ) else {
        return HashMap::new();
    };
    let Ok(rows) = stmt.query_map(params![fts_expr, bot_id, scope], |row| {
        let idx: i64 = row.get(0)?;
        let rank: f64 = row.get(1)?;
        Ok((u32::try_from(idx).unwrap_or(0), rank))
    }) else {
        return HashMap::new();
    };

    let mut out = HashMap::new();
    for (idx, rank) in rows.flatten() {
        out.entry(idx)
            .and_modify(|existing: &mut f64| {
                if rank.partial_cmp(existing) == Some(Ordering::Less) {
                    *existing = rank;
                }
            })
            .or_insert(rank);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::notes::NOTES_HEADER;

    #[test]
    fn list_write_concurrency_size_secret_and_bot_id_validation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");

        for bad in [
            "",
            ".hidden",
            "..",
            "a/b",
            "a\\b",
            "a..b",
            "bot with space",
            "bot\0id",
            "bot\nid",
            &"a".repeat(MAX_BOT_ID_LEN + 1),
        ] {
            assert!(
                matches!(
                    validate_bot_id(bad),
                    Err(BotNotesError::InvalidBotId { .. })
                ),
                "expected InvalidBotId for {bad:?}"
            );
            assert!(matches!(
                store.list_bot_notes(bad),
                Err(BotNotesError::InvalidBotId { .. })
            ));
        }

        assert_eq!(bot_scope_key("ops-bot"), "bot:ops-bot");

        let initial = store.list_bot_notes("ops-bot").expect("initial list");
        assert_eq!(initial.revision, None);
        assert!(initial.notes.is_empty());

        let body_first = format!("{NOTES_HEADER}- 2026-12-01: Deploy staging on Fridays.\n");
        let after_first = store
            .write_bot_notes("ops-bot", &body_first, None)
            .expect("first write");
        assert!(after_first.revision.is_some());
        assert_eq!(after_first.notes.len(), 1);
        assert_eq!(after_first.notes[0].text, "Deploy staging on Fridays.");

        let stale = store.write_bot_notes("ops-bot", &body_first, Some("stale-rev"));
        assert!(matches!(stale, Err(BotNotesError::Changed)));

        let oversized = "x".repeat((NOTES_SCAN_BYTES as usize) + 1);
        let too_large =
            store.write_bot_notes("ops-bot", &oversized, after_first.revision.as_deref());
        assert!(matches!(too_large, Err(BotNotesError::TooLarge { .. })));

        let fake_pem = format!(
            "{NOTES_HEADER}- 2026-12-01: -----BEGIN {} PRIVATE KEY-----\n",
            "TEST"
        );
        let secret_err =
            store.write_bot_notes("ops-bot", &fake_pem, after_first.revision.as_deref());
        assert!(matches!(
            secret_err,
            Err(BotNotesError::SecretRefused { .. })
        ));

        let body_second =
            format!("{body_first}- 2026-12-02: Run smoke tests before tagging releases.\n");
        let after_second = store
            .write_bot_notes("ops-bot", &body_second, after_first.revision.as_deref())
            .expect("second write");
        assert_eq!(after_second.notes.len(), 2);
        assert_ne!(after_second.revision, after_first.revision);
    }

    #[test]
    fn excludes_superseded_replaces_notes_from_search_hits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");

        let body = format!(
            "{NOTES_HEADER}\
             - 2026-12-01: Gateway listens on port 8080 (asked in req_1)\n\
             - 2026-12-02: Gateway listens on port 9090 (asked in req_2) (replaces: \"Gateway listens on port 8080\")\n\
             - 2026-12-03: Health endpoint is /healthz (asked in req_3)\n"
        );
        let written = store
            .write_bot_notes("gateway-bot", &body, None)
            .expect("write notes");
        assert_eq!(written.notes.len(), 3);
        assert_eq!(written.notes[0].replaced_by, Some(1));
        assert_eq!(written.notes[1].replaced_by, None);

        let old_port = store
            .search_bot_notes("gateway-bot", "8080", 10)
            .expect("search old port");
        assert_eq!(old_port.total_notes, 3);
        assert_eq!(old_port.active_notes, 2);
        assert!(
            old_port.hits.is_empty(),
            "superseded note must not appear in search hits"
        );

        let new_port = store
            .search_bot_notes("gateway-bot", "9090", 10)
            .expect("search new port");
        assert_eq!(new_port.total_notes, 3);
        assert_eq!(new_port.active_notes, 2);
        assert_eq!(new_port.hits.len(), 1);
        assert_eq!(new_port.hits[0].note_index, 1);
        assert_eq!(new_port.hits[0].text, "Gateway listens on port 9090");
    }

    #[test]
    fn enforces_strict_per_bot_isolation_and_partition_removal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");

        let notes_a = format!("{NOTES_HEADER}- 2026-12-01: Alpha canary key aurora-signal.\n");
        let notes_b = format!("{NOTES_HEADER}- 2026-12-01: Beta canary key boreal-beacon.\n");
        store
            .write_bot_notes("bot-alpha", &notes_a, None)
            .expect("write alpha");
        store
            .write_bot_notes("bot-beta", &notes_b, None)
            .expect("write beta");

        let alpha_hits = store
            .search_bot_notes("bot-alpha", "aurora-signal", 10)
            .expect("search alpha");
        assert_eq!(alpha_hits.hits.len(), 1);
        assert_eq!(alpha_hits.hits[0].bot_id, "bot-alpha");
        assert_eq!(alpha_hits.hits[0].scope, "bot:bot-alpha");

        let cross_leak = store
            .search_bot_notes("bot-beta", "aurora-signal", 10)
            .expect("search beta for alpha term");
        assert!(cross_leak.hits.is_empty());

        store
            .remove_bot_index("bot-alpha")
            .expect("remove alpha index");

        let beta_still_works = store
            .search_bot_notes("bot-beta", "boreal-beacon", 10)
            .expect("beta search unaffected");
        assert_eq!(beta_still_works.hits.len(), 1);
        assert_eq!(beta_still_works.hits[0].bot_id, "bot-beta");
    }

    #[test]
    fn cjk_tokenization_and_multilingual_bm25_search() {
        let ko_tokens = tokenize_cjk_aware("배포에서 서버를 김철수님께 전달");
        assert!(ko_tokens.contains(&"배포".to_owned()));
        assert!(ko_tokens.contains(&"서버".to_owned()));
        assert!(ko_tokens.contains(&"김철수".to_owned()));

        let ja_tokens = tokenize_cjk_aware("デプロイ設定と東京サーバー");
        assert!(ja_tokens.contains(&"デプ".to_owned()));
        assert!(ja_tokens.contains(&"設定".to_owned()));
        assert!(ja_tokens.contains(&"東京".to_owned()));
        assert!(ja_tokens.contains(&"サー".to_owned()));

        let zh_tokens = tokenize_cjk_aware("数据库配置与记忆检索");
        assert!(zh_tokens.contains(&"数据".to_owned()));
        assert!(zh_tokens.contains(&"配置".to_owned()));
        assert!(zh_tokens.contains(&"记忆".to_owned()));
        assert!(zh_tokens.contains(&"检索".to_owned()));

        let dir = tempfile::tempdir().expect("tempdir");
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
        let body = format!(
            "{NOTES_HEADER}\
             - 2026-12-01: 배포에서 문제가 생기면 김철수님께 보고하고 서버를 재시작한다.\n\
             - 2026-12-02: 東京サーバーのデプロイ設定は毎朝9時に確認する。\n\
             - 2026-12-03: 数据库配置变更后必须验证记忆检索准确率。\n\
             - 2026-12-04: English fallback note for mixed Deploy_Blue Tokyo pipeline.\n"
        );
        store
            .write_bot_notes("multi-bot", &body, None)
            .expect("write multilingual notes");

        let ko_res = store
            .search_bot_notes("multi-bot", "김철수 서버 배포", 5)
            .expect("korean search");
        assert!(!ko_res.hits.is_empty());
        assert_eq!(ko_res.hits[0].note_index, 0);

        let ja_res = store
            .search_bot_notes("multi-bot", "デプロイ設定", 5)
            .expect("japanese search");
        assert!(!ja_res.hits.is_empty());
        assert_eq!(ja_res.hits[0].note_index, 1);

        let ja_srv = store
            .search_bot_notes("multi-bot", "東京サーバー", 5)
            .expect("japanese server search");
        assert!(!ja_srv.hits.is_empty());
        assert_eq!(ja_srv.hits[0].note_index, 1);

        let zh_db = store
            .search_bot_notes("multi-bot", "数据库配置", 5)
            .expect("chinese db search");
        assert!(!zh_db.hits.is_empty());
        assert_eq!(zh_db.hits[0].note_index, 2);

        let zh_mem = store
            .search_bot_notes("multi-bot", "记忆检索", 5)
            .expect("chinese memory search");
        assert!(!zh_mem.hits.is_empty());
        assert_eq!(zh_mem.hits[0].note_index, 2);

        let mixed = store
            .search_bot_notes("multi-bot", "deploy_blue pipeline", 5)
            .expect("english mixed search");
        assert!(!mixed.hits.is_empty());
        assert_eq!(mixed.hits[0].note_index, 3);
    }

    #[test]
    fn deletes_and_transparently_rebuilds_derived_sqlite_index() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
        let body = format!(
            "{NOTES_HEADER}- 2026-12-01: Authoritative markdown survives index deletion.\n"
        );
        store
            .write_bot_notes("rebuild-bot", &body, None)
            .expect("write note");
        assert!(store.index_db_path().is_file());

        remove_sqlite_files(store.index_db_path());
        assert!(!store.index_db_path().exists());

        let rebuilt = store
            .search_bot_notes("rebuild-bot", "survives index deletion", 5)
            .expect("search rebuilds index");
        assert!(store.index_db_path().is_file());
        assert_eq!(rebuilt.hits.len(), 1);
        assert_eq!(
            rebuilt.hits[0].text,
            "Authoritative markdown survives index deletion."
        );
        assert_eq!(rebuilt.hits[0].match_kind, MemoryMatchKind::Exact);
    }

    #[test]
    fn canonical_path_and_legacy_fallback_read_search_and_migrate_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");

        // 1. Fresh write lands under canonical `memory/bots/<id>/MEMORY.md` (not legacy `bots/<id>/MEMORY.md`).
        let canon_body = format!("{NOTES_HEADER}- 2026-12-01: Canonical note in memory dir.\n");
        store
            .write_bot_notes("canon-bot", &canon_body, None)
            .expect("write canonical");
        let canon_path = notes::notes_path(dir.path(), "canon-bot");
        let legacy_path = notes::legacy_notes_path(dir.path(), "canon-bot");
        assert!(canon_path.is_file());
        assert!(!legacy_path.exists());

        // 2. Legacy-only notes under `bots/<id>/MEMORY.md` are read, snapshotted, and CJK-searched.
        let legacy_only_path = notes::legacy_notes_path(dir.path(), "legacy-bot");
        std::fs::create_dir_all(legacy_only_path.parent().unwrap()).expect("mkdir legacy");
        let legacy_body = format!(
            "{NOTES_HEADER}- 2026-11-15: 東京サーバーのリリース前に必ずスモークテストを実行する。\n"
        );
        std::fs::write(&legacy_only_path, &legacy_body).expect("write legacy file");
        assert!(!notes::notes_path(dir.path(), "legacy-bot").exists());

        let listed_legacy = store
            .list_bot_notes("legacy-bot")
            .expect("list legacy fallback");
        assert_eq!(listed_legacy.notes.len(), 1);
        assert!(listed_legacy.notes[0].text.contains("スモークテスト"));
        let legacy_rev = listed_legacy.revision.clone().expect("legacy revision");

        let snap_legacy = store
            .snapshot_bot_notes("legacy-bot", "東京サーバー")
            .expect("snapshot legacy fallback");
        assert_eq!(snap_legacy.revision.as_deref(), Some(legacy_rev.as_str()));
        assert!(snap_legacy.standing.contains("スモークテスト"));

        let hits_legacy = store
            .search_bot_notes("legacy-bot", "スモークテスト", 5)
            .expect("search legacy fallback");
        assert_eq!(hits_legacy.hits.len(), 1);

        // 3. Editing with expected_revision = legacy_rev migrates atomically to canonical path.
        let updated_body = format!("{NOTES_HEADER}- 2026-12-02: Migrated canonical policy.\n");
        let migrated = store
            .write_bot_notes("legacy-bot", &updated_body, Some(&legacy_rev))
            .expect("migrate write");
        assert!(notes::notes_path(dir.path(), "legacy-bot").is_file());
        assert_eq!(migrated.notes.len(), 1);
        assert_eq!(migrated.notes[0].text, "Migrated canonical policy.");

        // 4. Deleting all notes writes an empty canonical file so legacy notes are NOT resurrected.
        let cleared = store
            .write_bot_notes("legacy-bot", "", migrated.revision.as_deref())
            .expect("clear notes");
        assert!(cleared.notes.is_empty());
        let after_clear = store.list_bot_notes("legacy-bot").expect("list cleared");
        assert!(
            after_clear.notes.is_empty(),
            "legacy file must not resurrect deleted canonical notes"
        );

        // 5. Appending a replacement against a legacy-only bot preserves history, writes canonical,
        //    refuses secrets, and updates the index so superseded notes no longer match.
        let leg2_path = notes::legacy_notes_path(dir.path(), "legacy-append-bot");
        std::fs::create_dir_all(leg2_path.parent().unwrap()).expect("mkdir leg2");
        std::fs::write(
            &leg2_path,
            format!("{NOTES_HEADER}- 2026-11-20: Open PRs as drafts (asked in req_old)\n"),
        )
        .expect("write leg2");

        let secret_err = store.append_bot_note(
            "legacy-append-bot",
            "API token is ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
            "2026-12-02",
            Some("req_sec"),
            None,
        );
        assert!(matches!(
            secret_err,
            Err(BotNotesError::SecretRefused { .. })
        ));
        assert!(!notes::notes_path(dir.path(), "legacy-append-bot").exists());

        let appended = store
            .append_bot_note(
                "legacy-append-bot",
                "Open PRs ready for review",
                "2026-12-02",
                Some("req_new"),
                Some("Open PRs as drafts"),
            )
            .expect("append replacement");
        assert!(matches!(
            appended,
            notes::Saved::Wrote {
                correction: Some("replaced"),
                ..
            }
        ));
        assert!(notes::notes_path(dir.path(), "legacy-append-bot").is_file());

        let old_hits = store
            .search_bot_notes("legacy-append-bot", "drafts", 5)
            .expect("search replaced note");
        assert!(old_hits.hits.is_empty());
        let new_hits = store
            .search_bot_notes("legacy-append-bot", "ready for review", 5)
            .expect("search active note");
        assert_eq!(new_hits.hits.len(), 1);
    }
}
