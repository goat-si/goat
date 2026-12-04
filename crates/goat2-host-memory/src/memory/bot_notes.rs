//! Bot-notes unification with a shared derived BM25/FTS5 search index and
//! CJK-aware multilingual tokenization.
//!
//! Canonical note files live at `<data_dir>/memory/bots/<bot_id>/MEMORY.md` (with automatic
//! idempotent, lossless, symlink-safe migration from legacy `<data_dir>/bots/<bot_id>/MEMORY.md`)
//! and stay 100% compatible with [`crate::bot::notes`]. The derived index lives at
//! `<data_dir>/memory/.index/bot_notes.sqlite`, is delete-safe, and rebuilds
//! per-bot automatically whenever missing or whenever the authoritative file
//! revision drifts.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use goat2_contracts::{
    BotNoteSearchHit, BotNoteSearchResult, ChannelListBotNotesResult, MemoryMatchKind,
};
use goat2_memory::MemoryError;
use goat2_memory::io::{atomic_write, ensure_dir_no_symlinks};
use goat2_memory::paths::resolve_no_symlinks;
use goat2_memory::search::strip_hangul_suffix;
use goat2_memory::secrets::scan_for_secrets;
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;
use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;

use crate::bot::mcp::NOTES_LOCK;
use crate::bot::notes::{self, NOTES_SCAN_BYTES, WriteError};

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

/// Enforces bidirectional shared-memory isolation for a bot: returns `true` only when the bot is
/// permitted to read from or write to shared account memory (`exclude_shared_memory == false`).
pub fn bot_allows_shared_memory(exclude_shared_memory: bool) -> bool {
    !exclude_shared_memory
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

/// Outcome of migrating legacy `<data_dir>/bots/<bot_id>/MEMORY.md` into canonical
/// `<data_dir>/memory/bots/<bot_id>/MEMORY.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotNotesMigrationOutcome {
    /// No legacy file existed (fresh bot or already migrated).
    NoOp,
    /// Legacy file existed without a canonical file; copied atomically to canonical and cleaned up.
    MigratedLegacyToCanonical,
    /// Both files existed with identical normalized content; legacy duplicate removed.
    DeduplicatedIdentical,
    /// Both files existed with divergent content; merged losslessly into canonical and cleaned up.
    MergedDivergent { appended_lines: usize },
}

fn check_regular_or_missing_no_symlink(path: &Path) -> Result<bool, BotNotesError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(BotNotesError::SymlinkRefused {
                    path: path.display().to_string(),
                });
            }
            if !meta.is_file() {
                return Err(BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes path is not a regular file: {}",
                    path.display()
                ))));
            }
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(BotNotesError::Io(err)),
    }
}

/// Keep distinct full note lines, including their provenance, under a separate heading.
fn merge_bot_notes_lossless(canonical: &str, legacy: &str) -> String {
    let mut available: HashMap<String, usize> = HashMap::new();
    for note in notes::parse_lines(canonical) {
        *available.entry(note.raw).or_default() += 1;
    }
    let crlf_header = notes::NOTES_HEADER.replace('\n', "\r\n");
    let body = legacy
        .strip_prefix(notes::NOTES_HEADER)
        .or_else(|| legacy.strip_prefix(&crlf_header))
        .unwrap_or(legacy);
    let mut remaining = String::new();
    let mut missing = 0;
    let existing_headings: HashSet<&str> = canonical.lines().map(str::trim).collect();
    for line in body.split_inclusive('\n') {
        let parsed = notes::parse_lines(line);
        if let Some(note) = parsed.first() {
            let count = available.entry(note.raw.clone()).or_default();
            if *count > 0 {
                *count -= 1;
                continue;
            }
            missing += 1;
        } else if line.trim_start().starts_with('#') {
            if existing_headings.contains(line.trim()) {
                continue;
            }
            missing += 1;
        }
        remaining.push_str(line);
    }
    if missing == 0 {
        return canonical.to_owned();
    }
    let mut merged = canonical.to_owned();
    if !merged.is_empty() && !merged.ends_with('\n') {
        merged.push('\n');
    }
    merged.push_str("\n## Earlier notes\n\n");
    merged.push_str(&remaining);
    merged
}

fn notes_cover(candidate: &str, source: &str) -> bool {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for note in notes::parse_lines(candidate) {
        *counts.entry(note.raw).or_default() += 1;
    }
    notes::parse_lines(source).into_iter().all(|note| {
        let count = counts.entry(note.raw).or_default();
        if *count == 0 {
            false
        } else {
            *count -= 1;
            true
        }
    })
}

/// Record and verify ordinary memory revisions before removing the legacy copy.
fn record_migration_history(
    root: &Path,
    logical: &str,
    page_id: &str,
    legacy: &str,
    before: Option<&str>,
    after: &str,
) -> Result<(), BotNotesError> {
    use goat2_contracts::{
        MemoryHistoryEntry, MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind,
    };
    use goat2_memory::history::{
        AppendHistoryOptions, append_history_for_page, append_history_run, compute_unified_diff,
        read_history_for_page, read_history_runs,
    };
    use goat2_memory::io::{generate_ulid, now_rfc3339, revision_for};
    let config = goat2_memory::MemoryStoreConfig::default();
    let now = now_rfc3339();
    let mut entries = read_history_for_page(root, page_id, logical)?;
    for content in [Some(legacy), before, Some(after)].into_iter().flatten() {
        let revision = revision_for(content.as_bytes());
        if !entries
            .iter()
            .any(|e| e.revision == revision && e.content == content)
        {
            append_history_for_page(
                root,
                page_id,
                logical,
                MemoryHistoryEntry {
                    revision,
                    previous_revision: None,
                    at: now.clone(),
                    actor: "migration".into(),
                    source: None,
                    content: content.into(),
                },
                config.history_max_versions,
                config.history_max_bytes_per_file,
                AppendHistoryOptions {
                    pinned: true,
                    autosave: false,
                    coalesce_window_secs: config.history_autosave_coalesce_secs,
                    global_max_bytes: config.history_global_max_bytes,
                },
            )?;
            entries = read_history_for_page(root, page_id, logical)?;
        }
    }
    for content in [Some(legacy), before, Some(after)].into_iter().flatten() {
        let revision = revision_for(content.as_bytes());
        if !entries
            .iter()
            .any(|e| e.revision == revision && e.content == content)
        {
            return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
                "bot notes migration history verification failed".into(),
            )));
        }
    }
    if before != Some(after) {
        let before_revision = before.map(|v| revision_for(v.as_bytes()));
        let after_revision = Some(revision_for(after.as_bytes()));
        let existing = read_history_runs(root)?.into_iter().any(|run| {
            run.actor == "migration"
                && run.revertible
                && run.reverted_by.is_none()
                && run.files.iter().any(|f| {
                    f.path == logical
                        && f.page_id == page_id
                        && f.before_revision == before_revision
                        && f.after_revision == after_revision
                })
        });
        if !existing {
            let diff = compute_unified_diff(logical, before.unwrap_or(""), after);
            append_history_run(
                root,
                MemoryHistoryRun {
                    run_id: format!("run-{}", generate_ulid()),
                    kind: MemoryHistoryRunKind::Edit,
                    at: now,
                    actor: "migration".into(),
                    device_id: "local".into(),
                    summary: "Migrated bot notes".into(),
                    revertible: true,
                    reverted_by: None,
                    files: vec![MemoryHistoryRunFileDiff {
                        page_id: page_id.into(),
                        path: logical.into(),
                        before_revision: before_revision.clone(),
                        after_revision: after_revision.clone(),
                        unified_diff: diff.unified_diff,
                        facts_added: diff.facts_added,
                        facts_moved_to_history: diff.facts_moved_to_history,
                        facts_removed: diff.facts_removed,
                    }],
                },
                config.history_global_max_bytes,
            )?;
        }
        if !read_history_runs(root)?.into_iter().any(|run| {
            run.actor == "migration"
                && run.revertible
                && run.reverted_by.is_none()
                && run.files.iter().any(|f| {
                    f.path == logical
                        && f.page_id == page_id
                        && f.before_revision == before_revision
                        && f.after_revision == after_revision
                })
        }) {
            return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
                "bot notes migration run verification failed".into(),
            )));
        }
    }
    // A global history trim during the run write may have evicted a revision.
    let entries = read_history_for_page(root, page_id, logical)?;
    if [Some(legacy), before, Some(after)]
        .into_iter()
        .flatten()
        .any(|content| {
            !entries
                .iter()
                .any(|e| e.revision == revision_for(content.as_bytes()) && e.content == content)
        })
    {
        return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
            "bot notes migration history verification failed".into(),
        )));
    }
    Ok(())
}

/// Idempotent, lossless migration from the legacy bot notes file.
pub fn migrate_legacy_bot_notes(
    data_dir: &Path,
    bot_id: &str,
) -> Result<BotNotesMigrationOutcome, BotNotesError> {
    migrate_legacy_bot_notes_checked(data_dir, bot_id, || Ok(()))
}

fn migrate_legacy_bot_notes_checked(
    data_dir: &Path,
    bot_id: &str,
    verify: impl FnOnce() -> Result<(), BotNotesError>,
) -> Result<BotNotesMigrationOutcome, BotNotesError> {
    validate_bot_id(bot_id)?;
    let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let legacy_rel = Path::new("bots").join(bot_id).join("MEMORY.md");
    let canonical_rel = Path::new("memory")
        .join("bots")
        .join(bot_id)
        .join("MEMORY.md");
    let legacy_path = resolve_no_symlinks(data_dir, &legacy_rel).map_err(map_memory_err)?;
    let canonical_path = resolve_no_symlinks(data_dir, &canonical_rel).map_err(map_memory_err)?;
    if !check_regular_or_missing_no_symlink(&legacy_path)? {
        return Ok(BotNotesMigrationOutcome::NoOp);
    }
    let canonical_exists = check_regular_or_missing_no_symlink(&canonical_path)?;
    let legacy = fs::read_to_string(&legacy_path)?;
    let canonical = if canonical_exists {
        Some(fs::read_to_string(&canonical_path)?)
    } else {
        None
    };
    let root = data_dir.join("memory");
    let logical = format!("bots/{bot_id}/MEMORY.md");
    let mut before = canonical.clone();
    let mut after = match canonical.as_deref() {
        None => legacy.clone(),
        Some(current) if current.replace("\r\n", "\n") == legacy.replace("\r\n", "\n") => {
            current.to_owned()
        }
        Some(current) => merge_bot_notes_lossless(current, &legacy),
    };
    // A prior attempt may have written the file but failed before removing the legacy copy.
    // Its ordinary history run supplies the pre-image and proves exactly what was applied.
    if let Some(current) = canonical.as_deref() {
        let page_id = goat2_memory::io::resolve_page_id(&logical, current, Some(current));
        let current_rev = goat2_memory::io::revision_for(current.as_bytes());
        for run in goat2_memory::history::read_history_runs(&root)? {
            if run.actor != "migration" || !run.revertible || run.reverted_by.is_some() {
                continue;
            }
            for file in run.files {
                if file.path != logical
                    || file.page_id != page_id
                    || file.after_revision.as_deref() != Some(&current_rev)
                {
                    continue;
                }
                let previous = match file.before_revision.as_deref() {
                    Some(rev) => Some(
                        goat2_memory::history::find_revision_content(
                            &root, &page_id, &logical, rev,
                        )?
                        .ok_or_else(|| {
                            BotNotesError::Memory(MemoryError::InvalidRequest(
                                "bot notes migration preimage is missing".into(),
                            ))
                        })?,
                    ),
                    None => None,
                };
                let expected = match previous.as_deref() {
                    Some(old) if old != legacy => merge_bot_notes_lossless(old, &legacy),
                    _ => legacy.clone(),
                };
                if expected == current {
                    before = previous;
                    after = current.to_owned();
                    break;
                }
            }
        }
    }
    let page_id = goat2_memory::io::resolve_page_id(&logical, &after, before.as_deref());
    ensure_dir_no_symlinks(data_dir, &Path::new("memory").join("bots").join(bot_id))
        .map_err(map_memory_err)?;
    record_migration_history(
        &root,
        &logical,
        &page_id,
        &legacy,
        before.as_deref(),
        &after,
    )?;
    if canonical.as_deref() != Some(after.as_str()) {
        atomic_write(data_dir, &canonical_rel, after.as_bytes()).map_err(map_memory_err)?;
    }
    let verified = fs::read_to_string(&canonical_path)?;
    if verified != after
        || fs::read_to_string(&legacy_path)? != legacy
        || !notes_cover(&verified, &legacy)
        || canonical
            .as_deref()
            .is_some_and(|old| !notes_cover(&verified, old))
    {
        return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
            "bot notes migration file verification failed".into(),
        )));
    }
    verify()?;
    // Recheck the durable revisions and run after the canonical file write.
    record_migration_history(
        &root,
        &logical,
        &page_id,
        &legacy,
        before.as_deref(),
        &after,
    )?;
    fs::remove_file(&legacy_path)?;
    if let Some(dir) = legacy_path.parent() {
        let _ = fs::remove_dir(dir);
    }
    Ok(match canonical {
        None => BotNotesMigrationOutcome::MigratedLegacyToCanonical,
        Some(ref value) if value.replace("\r\n", "\n") == legacy.replace("\r\n", "\n") => {
            BotNotesMigrationOutcome::DeduplicatedIdentical
        }
        Some(ref value) => BotNotesMigrationOutcome::MergedDivergent {
            appended_lines: notes::parse_lines(&after)
                .len()
                .saturating_sub(notes::parse_lines(value).len()),
        },
    })
}

/// Scans `<data_dir>/bots/*` and migrates every valid legacy bot `MEMORY.md` file into canonical
/// `<data_dir>/memory/bots/<bot_id>/MEMORY.md`.
pub fn migrate_all_legacy_bot_notes(
    data_dir: &Path,
) -> Result<Vec<(String, BotNotesMigrationOutcome)>, BotNotesError> {
    let bots_dir = resolve_no_symlinks(data_dir, Path::new("bots")).map_err(map_memory_err)?;
    let meta = match fs::symlink_metadata(&bots_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(BotNotesError::Io(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(BotNotesError::SymlinkRefused {
            path: bots_dir.display().to_string(),
        });
    }
    if !meta.is_dir() {
        return Ok(Vec::new());
    }

    let mut outcomes = Vec::new();
    for entry in fs::read_dir(&bots_dir)? {
        let entry = entry?;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Skip regular files (e.g. `<data_dir>/bots/<botId>.json` profile files) and symlinks so
        // only real per-bot subdirectories (`<data_dir>/bots/<botId>/MEMORY.md`) are migrated.
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(bot_id) = name.to_str() else {
            continue;
        };
        if validate_bot_id(bot_id).is_err() {
            continue;
        }
        match migrate_legacy_bot_notes(data_dir, bot_id) {
            Ok(BotNotesMigrationOutcome::NoOp) => {}
            Ok(outcome) => outcomes.push((bot_id.to_owned(), outcome)),
            Err(err) => {
                tracing::warn!(bot = %bot_id, %err, "skipped legacy bot-notes migration for bot");
            }
        }
    }
    Ok(outcomes)
}

/// Unified bot-notes store combining canonical `<data_dir>/memory/bots/<bot_id>/MEMORY.md` files
/// (with automatic lossless migration from legacy `<data_dir>/bots/<bot_id>/MEMORY.md`) with a
/// derived, delete-safe BM25/FTS5 SQLite index at `<data_dir>/memory/.index/bot_notes.sqlite`.
pub struct UnifiedBotNotesStore {
    data_dir: PathBuf,
    index_db_path: PathBuf,
    lock: Mutex<()>,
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
            lock: Mutex::new(()),
            writes_since_maintenance: AtomicU64::new(0),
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

    /// Best-effort SQLite hygiene: bounded incremental vacuum + non-blocking WAL checkpoint.
    /// Never fails callers or stalls concurrent readers/writers on `SQLITE_BUSY`.
    pub fn maintain(&self, truncate: bool) {
        let _guard = self.lock_store();
        if !self.index_db_path.exists() {
            return;
        }
        if let Ok(conn) = self.open_index_db() {
            maintain_sqlite(&conn, SQLITE_INCREMENTAL_VACUUM_PAGES, truncate);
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

    fn lock_store(&self) -> MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
        let _guard = self.lock_store();
        let mut conn = self.open_index_db()?;
        if sync_bot_index_locked(&mut conn, bot_id, &listed)? {
            self.maybe_maintain_locked(&conn);
        }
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

        let _guard = self.lock_store();
        let mut conn = self.open_index_db()?;
        if sync_bot_index_locked(&mut conn, bot_id, &listed)? {
            self.maybe_maintain_locked(&conn);
        }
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
        let _guard = self.lock_store();
        let mut conn = self.open_index_db()?;
        if sync_bot_index_locked(&mut conn, bot_id, &listed)? {
            self.maybe_maintain_locked(&conn);
        }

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
                revision: listed.revision,
                incomplete: listed.truncated,
            });
        }

        let rows = load_bot_rows(&conn, bot_id, &scope)?;
        if rows.is_empty() {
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

        let fts_ranks = query_fts_candidates(&conn, bot_id, &scope, &norm_query, &query_tokens);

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
        self.maybe_maintain_locked(&conn);
        Ok(())
    }
}

fn match_kind_rank(kind: MemoryMatchKind) -> u8 {
    match kind {
        MemoryMatchKind::Exact => 3,
        MemoryMatchKind::Hybrid => 2,
        MemoryMatchKind::Fts | MemoryMatchKind::Semantic => 1,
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

static LEGACY_AUTO_VACUUM_ATTEMPTED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

fn mark_legacy_auto_vacuum_attempted(db_path: &Path) -> bool {
    let set = LEGACY_AUTO_VACUUM_ATTEMPTED.get_or_init(|| Mutex::new(HashSet::new()));
    let mut guard = set.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.insert(db_path.to_path_buf())
}

fn configure_auto_vacuum(conn: &Connection, db_path: &Path) -> Result<(), rusqlite::Error> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current == 2 {
        return Ok(());
    }
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        return Ok(());
    }
    if !mark_legacy_auto_vacuum_attempted(db_path) {
        return Ok(());
    }
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let db_bytes = page_count.saturating_mul(page_size);
    if db_bytes <= AUTO_VACUUM_MIGRATION_MAX_BYTES {
        let _ = conn.busy_timeout(Duration::ZERO);
        let migrate_res = conn
            .pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .and_then(|()| conn.execute_batch("VACUUM;"));
        conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
        if let Err(err) = migrate_res {
            tracing::warn!(
                path = %db_path.display(),
                error = %err,
                "bot_notes legacy auto_vacuum VACUUM skipped; will retry on next restart"
            );
        }
    }
    Ok(())
}

fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
    // PRAGMA incremental_vacuum(N) yields one row per freed page; step through all rows so
    // up to N pages are reclaimed rather than stopping after 1 page.
    if let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({vacuum_pages});"))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
    }
}

fn open_and_init_db(db_path: &Path) -> Result<Connection, BotNotesError> {
    let conn = Connection::open(db_path)?;
    conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
    configure_auto_vacuum(&conn, db_path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "wal_autocheckpoint", SQLITE_WAL_AUTOCHECKPOINT_PAGES)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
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
) -> Result<bool, BotNotesError> {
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
        return Ok(false);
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
    Ok(true)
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
    fn bot_notes_enables_incremental_auto_vacuum_and_checkpoints_wal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
        let db_path = store.index_db_path().to_path_buf();

        // Keep an idle connection open so WAL mode retains `-wal` across operations.
        let observer = Connection::open(&db_path).expect("open observer");
        let auto_vacuum: i64 = observer
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .expect("query auto_vacuum");
        assert_eq!(
            auto_vacuum, 2,
            "expected bot_notes.sqlite auto_vacuum = INCREMENTAL (2)"
        );
        let journal_mode: String = observer
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .expect("query journal_mode");
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

        let payload = "p".repeat(4096);
        for i in 0..32 {
            let bot_id = format!("hygiene-bot-{i}");
            let body = format!("{NOTES_HEADER}- 2026-12-01: hygiene note {i} {payload}\n");
            store
                .write_bot_notes(&bot_id, &body, None)
                .expect("write bot notes");
        }
        for i in 0..24 {
            store
                .remove_bot_index(&format!("hygiene-bot-{i}"))
                .expect("remove bot index");
        }

        let freelist_before: i64 = observer
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .expect("query freelist_before");
        assert!(
            freelist_before > 20,
            "expected > 20 freelist pages before vacuum, got {freelist_before}"
        );

        // Concurrent reader transaction must not block maintenance.
        {
            let reader = Connection::open(&db_path).expect("open reader");
            reader.execute_batch("BEGIN DEFERRED;").expect("begin read");
            let _: i64 = reader
                .query_row("SELECT COUNT(*) FROM bot_note_meta", [], |r| r.get(0))
                .expect("read under tx");
            store.maintain(true);
            reader.execute_batch("COMMIT;").expect("end read");
        }

        store.maintain(true);

        let freelist_after: i64 = observer
            .pragma_query_value(None, "freelist_count", |r| r.get(0))
            .expect("query freelist_after");
        assert!(
            freelist_before - freelist_after >= 20,
            "expected incremental_vacuum to free >= 20 pages in one pass (before={freelist_before}, after={freelist_after})"
        );

        let mut wal_name = db_path.as_os_str().to_owned();
        wal_name.push("-wal");
        let wal_path = PathBuf::from(wal_name);
        if wal_path.exists() {
            assert_eq!(
                fs::metadata(&wal_path).expect("wal metadata").len(),
                0,
                "expected bot_notes.sqlite-wal to be truncated to 0 bytes after maintenance"
            );
        }

        let surviving = store
            .search_bot_notes("hygiene-bot-31", "hygiene note 31", 5)
            .expect("surviving bot searchable");
        assert_eq!(surviving.hits.len(), 1);
    }

    #[test]
    fn bot_notes_migrates_legacy_auto_vacuum_none_to_incremental() {
        let dir = tempfile::tempdir().expect("tempdir");
        let index_dir = dir.path().join(INDEX_REL_DIR);
        fs::create_dir_all(&index_dir).expect("create index dir");
        let db_path = dir.path().join(INDEX_REL_PATH);
        {
            let legacy = Connection::open(&db_path).expect("open legacy");
            legacy
                .pragma_update(None, "journal_mode", "WAL")
                .expect("wal");
            legacy
                .execute_batch(
                    "CREATE TABLE legacy_marker (id INTEGER PRIMARY KEY, label TEXT NOT NULL);
                     INSERT INTO legacy_marker (id, label) VALUES (1, 'preserved');",
                )
                .expect("legacy table");
            let mode: i64 = legacy
                .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .expect("query legacy mode");
            assert_eq!(mode, 0);
        }

        let _store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
        let raw = Connection::open(&db_path).expect("reopen raw");
        let mode: i64 = raw
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .expect("query migrated mode");
        assert_eq!(
            mode, 2,
            "legacy bot_notes.sqlite should migrate to INCREMENTAL (2)"
        );
        let preserved: String = raw
            .query_row("SELECT label FROM legacy_marker WHERE id = 1", [], |r| {
                r.get(0)
            })
            .expect("legacy row preserved");
        assert_eq!(preserved, "preserved");
    }

    #[test]
    fn bot_notes_legacy_auto_vacuum_skips_fast_on_lock_and_does_not_retry_in_process() {
        use std::time::Instant;

        // 1) WAL-mode legacy DB with an active write lock: opening and reading UnifiedBotNotesStore
        //    must skip VACUUM immediately (0ms busy_timeout) instead of stalling 5s, and must not
        //    retry VACUUM on subsequent operations in the same process.
        let dir = tempfile::tempdir().expect("tempdir");
        let index_dir = dir.path().join(INDEX_REL_DIR);
        fs::create_dir_all(&index_dir).expect("create index dir");
        let db_path = dir.path().join(INDEX_REL_PATH);
        {
            let legacy = Connection::open(&db_path).expect("open legacy");
            legacy
                .pragma_update(None, "journal_mode", "WAL")
                .expect("wal");
            legacy
                .execute_batch(
                    "CREATE TABLE bot_note_meta (
                        bot_id TEXT PRIMARY KEY,
                        scope TEXT NOT NULL,
                        revision TEXT,
                        total_notes INTEGER NOT NULL,
                        active_notes INTEGER NOT NULL,
                        updated_at TEXT NOT NULL
                     );
                     CREATE TABLE bot_note_rows (
                        bot_id TEXT NOT NULL,
                        scope TEXT NOT NULL,
                        note_index INTEGER NOT NULL,
                        date TEXT,
                        text TEXT NOT NULL,
                        tokens TEXT NOT NULL,
                        PRIMARY KEY (bot_id, note_index)
                     );
                     CREATE VIRTUAL TABLE bot_note_fts USING fts5(
                        bot_id UNINDEXED,
                        scope UNINDEXED,
                        note_index UNINDEXED,
                        text,
                        tokens,
                        tokenize = 'trigram'
                     );
                     INSERT INTO bot_note_meta (bot_id, scope, revision, total_notes, active_notes, updated_at)
                     VALUES ('locked-bot', 'bot:locked-bot', NULL, 0, 0, '2026-12-01T00:00:00Z');",
                )
                .expect("legacy schema");
            let mode: i64 = legacy
                .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .expect("query legacy mode");
            assert_eq!(mode, 0);
        }

        let blocker = Connection::open(&db_path).expect("open blocker");
        blocker
            .execute_batch("BEGIN IMMEDIATE;")
            .expect("begin write lock");
        // Prove the write lock is held before timing anything: a second writer fails at once.
        let probe = Connection::open(&db_path).expect("open probe");
        probe
            .busy_timeout(Duration::ZERO)
            .expect("probe busy timeout");
        let probe_err = probe
            .execute_batch("BEGIN IMMEDIATE;")
            .expect_err("the blocker must hold the write lock");
        assert!(
            matches!(
                &probe_err,
                rusqlite::Error::SqliteFailure(e, _) if e.code == rusqlite::ErrorCode::DatabaseBusy
            ),
            "probe writer must see the blocker's lock: {probe_err}"
        );
        drop(probe);

        // Time only the guarded section: the first VACUUM attempt for this path, on a connection set
        // up as open_and_init_db sets it up. Waiting on the lock would take the whole busy timeout;
        // skipping it takes a few pragmas. (Timing the whole store open also timed schema setup and
        // disk syncs, which lost the race on a loaded machine.)
        let conn = Connection::open(&db_path).expect("open conn");
        conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
            .expect("set busy timeout");
        let started = Instant::now();
        configure_auto_vacuum(&conn, &db_path).expect("configure under write lock");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "VACUUM under a write lock must be skipped at once, not wait out the busy timeout (took {elapsed:?})"
        );
        let restored_timeout: i64 = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .expect("query busy_timeout");
        assert_eq!(restored_timeout, SQLITE_BUSY_TIMEOUT_MS as i64);
        drop(conn);

        // The store still opens and reads under the lock. Its open finds the path already attempted
        // and does not try VACUUM again; it must not wait out the busy timeout on anything else.
        let started_open = Instant::now();
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
        let listed = store.list_bot_notes("locked-bot").expect("list notes");
        let elapsed_open = started_open.elapsed();
        assert!(listed.notes.is_empty());
        assert!(
            elapsed_open < Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS),
            "opening/reading legacy DB under lock must not block for 5s (took {elapsed_open:?})"
        );

        blocker.execute_batch("ROLLBACK;").expect("end write lock");
        drop(blocker);

        // Subsequent operations in the same store/process must not retry VACUUM: with the lock gone a
        // retry would succeed and switch auto_vacuum to INCREMENTAL (2), so the mode staying 0 below
        // is the proof.
        let listed_again = store.list_bot_notes("locked-bot").expect("list again");
        assert!(listed_again.notes.is_empty());

        let raw = Connection::open(&db_path).expect("reopen raw");
        let mode: i64 = raw
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .expect("query auto_vacuum after operations");
        assert_eq!(
            mode, 0,
            "failed legacy auto_vacuum migration should not be retried within the same process"
        );

        // 2) Rollback-journal legacy DB with a concurrent reader holding a read transaction:
        //    configure_auto_vacuum skips VACUUM immediately, restores busy_timeout, and does not
        //    retry after the reader commits.
        let reader_dir = tempfile::tempdir().expect("reader tempdir");
        let reader_db = reader_dir.path().join("legacy_reader.sqlite");
        {
            let legacy = Connection::open(&reader_db).expect("open legacy rollback db");
            legacy
                .execute_batch(
                    "CREATE TABLE marker (id INTEGER PRIMARY KEY);
                     INSERT INTO marker (id) VALUES (1);",
                )
                .expect("create marker");
            let mode: i64 = legacy
                .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .expect("query mode");
            assert_eq!(mode, 0);
        }

        let reader = Connection::open(&reader_db).expect("open reader");
        reader
            .execute_batch("BEGIN DEFERRED;")
            .expect("begin read tx");
        let count: i64 = reader
            .query_row("SELECT COUNT(*) FROM marker", [], |r| r.get(0))
            .expect("read under tx");
        assert_eq!(count, 1);

        let conn = Connection::open(&reader_db).expect("open conn");
        conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))
            .expect("set busy timeout");
        let started_reader = Instant::now();
        configure_auto_vacuum(&conn, &reader_db).expect("configure under reader");
        let elapsed_reader = started_reader.elapsed();
        assert!(
            elapsed_reader < Duration::from_millis(500),
            "configure_auto_vacuum under concurrent reader must not block for 5s (took {elapsed_reader:?})"
        );
        let restored_timeout: i64 = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .expect("query busy_timeout");
        assert_eq!(restored_timeout, SQLITE_BUSY_TIMEOUT_MS as i64);

        reader.execute_batch("COMMIT;").expect("commit read tx");
        drop(reader);

        configure_auto_vacuum(&conn, &reader_db).expect("second configure skips retry");
        let reader_mode: i64 = conn
            .pragma_query_value(None, "auto_vacuum", |r| r.get(0))
            .expect("query reader db auto_vacuum");
        assert_eq!(
            reader_mode, 0,
            "failed legacy auto_vacuum migration under concurrent reader must not retry in process"
        );
    }

    #[test]
    fn migration_preserves_distinct_provenance_and_records_legacy_history() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = notes::legacy_notes_path(dir.path(), "provenance-bot");
        let canonical = notes::v2_notes_path(dir.path(), "provenance-bot");
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::create_dir_all(canonical.parent().unwrap()).unwrap();
        let old = "- 2026-12-01: Same note. (asked in old)\n";
        let current = "- 2026-12-01: Same note. (asked in new)\n";
        fs::write(&legacy, old).unwrap();
        fs::write(&canonical, current).unwrap();
        migrate_legacy_bot_notes(dir.path(), "provenance-bot").unwrap();
        let merged = fs::read_to_string(&canonical).unwrap();
        assert!(merged.contains("Earlier notes"));
        assert!(merged.contains(old));
        assert!(merged.contains(current));
        let logical = "bots/provenance-bot/MEMORY.md";
        let page_id = goat2_memory::io::resolve_page_id(logical, &merged, Some(current));
        let history = goat2_memory::history::read_history_for_page(
            &dir.path().join("memory"),
            &page_id,
            logical,
        )
        .unwrap();
        assert!(history.iter().any(|entry| entry.content == old));
        assert_eq!(
            migrate_legacy_bot_notes(dir.path(), "provenance-bot").unwrap(),
            BotNotesMigrationOutcome::NoOp
        );
        assert_eq!(fs::read_to_string(&canonical).unwrap(), merged);
        let root = dir.path().join("memory");
        let runs = goat2_memory::history::read_history_runs(&root).unwrap();
        let run = runs.iter().find(|run| run.actor == "migration").unwrap();
        let mut store = goat2_memory::MemoryStore::open(&root, "test-device").unwrap();
        store.revert_run(&run.run_id, None, "test").unwrap();
        assert_eq!(fs::read_to_string(&canonical).unwrap(), current);
    }

    #[test]
    fn migration_verification_failure_keeps_legacy_and_retry_has_one_run() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = notes::legacy_notes_path(dir.path(), "retry-bot");
        let canonical = notes::v2_notes_path(dir.path(), "retry-bot");
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::create_dir_all(canonical.parent().unwrap()).unwrap();
        let old = "- 2026-12-01: old (asked in old)\n";
        let current = "- 2026-12-02: current (asked in new)\n";
        fs::write(&legacy, old).unwrap();
        fs::write(&canonical, current).unwrap();
        let failed = migrate_legacy_bot_notes_checked(dir.path(), "retry-bot", || {
            Err(BotNotesError::Memory(MemoryError::InvalidRequest(
                "injected verification failure".into(),
            )))
        });
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&legacy).unwrap(), old);
        let once = fs::read_to_string(&canonical).unwrap();
        assert!(once.contains(old));
        migrate_legacy_bot_notes(dir.path(), "retry-bot").unwrap();
        assert!(!legacy.exists());
        assert_eq!(fs::read_to_string(&canonical).unwrap(), once);
        let runs = goat2_memory::history::read_history_runs(&dir.path().join("memory")).unwrap();
        assert_eq!(runs.iter().filter(|r| r.actor == "migration").count(), 1);
        assert_eq!(
            migrate_legacy_bot_notes(dir.path(), "retry-bot").unwrap(),
            BotNotesMigrationOutcome::NoOp
        );
    }

    #[test]
    fn migrates_legacy_bot_notes_fresh_idempotently_and_uses_canonical_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let legacy_path = notes::legacy_notes_path(dir.path(), "ops-bot");
        let canonical_path = notes::v2_notes_path(dir.path(), "ops-bot");
        fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        let legacy_body = format!("{NOTES_HEADER}- 2026-12-01: Run canary check before deploy.\n");
        fs::write(&legacy_path, &legacy_body).unwrap();

        let first = migrate_legacy_bot_notes(dir.path(), "ops-bot").expect("fresh migration");
        assert_eq!(first, BotNotesMigrationOutcome::MigratedLegacyToCanonical);
        assert!(!legacy_path.exists(), "legacy file should be cleaned up");
        assert!(canonical_path.is_file(), "canonical file must exist");
        assert_eq!(fs::read_to_string(&canonical_path).unwrap(), legacy_body);

        // Second run is a clean idempotent no-op.
        let second = migrate_legacy_bot_notes(dir.path(), "ops-bot").expect("idempotent second");
        assert_eq!(second, BotNotesMigrationOutcome::NoOp);
        assert_eq!(fs::read_to_string(&canonical_path).unwrap(), legacy_body);

        // UnifiedBotNotesStore reads and writes canonical path seamlessly.
        let store = UnifiedBotNotesStore::open(dir.path().to_path_buf()).expect("open store");
        let hits = store
            .search_bot_notes("ops-bot", "canary check", 5)
            .expect("search migrated canonical note");
        assert_eq!(hits.hits.len(), 1);
        assert_eq!(hits.hits[0].text, "Run canary check before deploy.");
    }

    #[test]
    fn migrates_identical_and_divergent_bot_notes_losslessly() {
        let dir = tempfile::tempdir().expect("tempdir");

        // 1. Identical content -> DeduplicatedIdentical.
        let leg_same = notes::legacy_notes_path(dir.path(), "same-bot");
        let can_same = notes::v2_notes_path(dir.path(), "same-bot");
        fs::create_dir_all(leg_same.parent().unwrap()).unwrap();
        fs::create_dir_all(can_same.parent().unwrap()).unwrap();
        fs::write(&leg_same, "- 2026-12-01: Identical rule.\r\n").unwrap();
        fs::write(&can_same, "- 2026-12-01: Identical rule.\n").unwrap();
        let out_same = migrate_legacy_bot_notes(dir.path(), "same-bot").expect("dedup identical");
        assert_eq!(out_same, BotNotesMigrationOutcome::DeduplicatedIdentical);
        assert!(!leg_same.exists());
        assert_eq!(
            fs::read_to_string(&can_same).unwrap(),
            "- 2026-12-01: Identical rule.\n"
        );

        // 2. Divergent content -> lossless merge preserving all canonical + unique legacy lines.
        let leg_div = notes::legacy_notes_path(dir.path(), "div-bot");
        let can_div = notes::v2_notes_path(dir.path(), "div-bot");
        fs::create_dir_all(leg_div.parent().unwrap()).unwrap();
        fs::create_dir_all(can_div.parent().unwrap()).unwrap();
        fs::write(
            &can_div,
            "## Current\n- 2026-12-01: Shared duplicated note.\n- 2026-12-02: Canonical only note.\n",
        )
        .unwrap();
        fs::write(
            &leg_div,
            format!(
                "{NOTES_HEADER}## Archive\n- 2026-12-01: Shared duplicated note.\n- 2026-11-28: Legacy unique note alpha.\n- 2026-11-29: Legacy unique note beta.\n"
            ),
        )
        .unwrap();

        let out_div = migrate_legacy_bot_notes(dir.path(), "div-bot").expect("merge divergent");
        assert_eq!(
            out_div,
            BotNotesMigrationOutcome::MergedDivergent { appended_lines: 2 }
        );
        assert!(!leg_div.exists());
        let merged = fs::read_to_string(&can_div).unwrap();
        assert!(merged.contains("## Current"));
        assert!(merged.contains("## Archive"));
        assert!(merged.contains("Canonical only note."));
        assert!(merged.contains("Legacy unique note alpha."));
        assert!(merged.contains("Legacy unique note beta."));
        assert_eq!(
            merged.matches("Shared duplicated note.").count(),
            1,
            "duplicate line must not be appended twice: {merged}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn migration_refuses_symlinks_on_legacy_and_canonical_paths() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("outside dir");
        let secret_target = outside.path().join("secret.md");
        fs::write(&secret_target, "DO NOT TOUCH\n").unwrap();

        // 1. Symlink at legacy file path -> SymlinkRefused.
        let leg_dir = dir.path().join("bots").join("sym-legacy");
        fs::create_dir_all(&leg_dir).unwrap();
        symlink(&secret_target, leg_dir.join("MEMORY.md")).unwrap();
        let err1 = migrate_legacy_bot_notes(dir.path(), "sym-legacy");
        assert!(
            matches!(err1, Err(BotNotesError::SymlinkRefused { .. })),
            "expected SymlinkRefused for legacy symlink, got {err1:?}"
        );
        assert_eq!(
            fs::read_to_string(&secret_target).unwrap(),
            "DO NOT TOUCH\n"
        );

        // 2. Symlink at canonical file path -> SymlinkRefused, legacy preserved, target untouched.
        let leg2 = notes::legacy_notes_path(dir.path(), "sym-canon");
        fs::create_dir_all(leg2.parent().unwrap()).unwrap();
        fs::write(&leg2, "- 2026-12-01: Safe legacy note.\n").unwrap();
        let can2_dir = dir.path().join("memory").join("bots").join("sym-canon");
        fs::create_dir_all(&can2_dir).unwrap();
        symlink(&secret_target, can2_dir.join("MEMORY.md")).unwrap();
        let err2 = migrate_legacy_bot_notes(dir.path(), "sym-canon");
        assert!(
            matches!(err2, Err(BotNotesError::SymlinkRefused { .. })),
            "expected SymlinkRefused for canonical symlink, got {err2:?}"
        );
        assert!(leg2.is_file(), "legacy file must not be deleted on failure");
        assert_eq!(
            fs::read_to_string(&secret_target).unwrap(),
            "DO NOT TOUCH\n"
        );
    }
}
