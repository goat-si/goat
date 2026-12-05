//! Incremental JSONL, JSON, and SQLite scanner for the Usage Ledger.
//!
//! Discovers session logs under the configured Codex, Claude, Gemini CLI, Antigravity,
//! OpenCode, and Cursor roots, tracks byte offsets / file identities in [`CursorStore`],
//! handles truncation/rotation and partial trailing lines cleanly, and normalizes events
//! into non-overlapping [`TokenCounts`].

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Timelike, Utc};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::antigravity_proto::scan_antigravity_sqlite_db;
use super::cursor::{
    CodexCumulativeTotals, CursorStore, FileCursor, FileParserState, HEAD_HASH_MAX_BYTES,
    compute_head_hash,
};
use super::pricing::calculate_cost;
use super::pricing_catalog::{PricingCatalog, calculate_cost_with_catalog};
use super::provider_scanners::{
    parse_antigravity_line, parse_cursor_line, parse_gemini_chat_json, parse_gemini_line,
    parse_grok_line, parse_opencode_message_file, parse_pi_line, scan_cursor_sqlite_db,
    scan_opencode_sqlite_db,
};
use super::types::{ScanStats, TokenCounts, UsageEvent, UsageLedgerConfig, UsageProvider};

const READER_BUFFER_CAPACITY: usize = 64 * 1024;
const EPOCH_MILLIS_THRESHOLD: i64 = 1_000_000_000_000;
/// Maximum timestamp gap (in milliseconds) for copied ancestor `token_count` lines at
/// the start of a forked or subagent Codex rollout.
const CODEX_FORK_BURST_WINDOW_MS: i64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileFormat {
    Jsonl,
    GeminiJson,
    OpenCodeJson,
    OpenCodeSqlite,
    AntigravitySqlite,
    CursorSqlite,
}

struct DiscoveredFile {
    key: String,
    path: PathBuf,
    provider: UsageProvider,
    format: FileFormat,
}

enum LineRead {
    Line { bytes: u64 },
    Oversized { bytes: u64 },
    PartialTrailing,
    BudgetExceeded,
    Eof,
}

/// Discover and incrementally scan all configured provider logs, updating `store`.
pub fn scan_all(config: &UsageLedgerConfig, store: &mut CursorStore) -> ScanStats {
    scan_all_with_pricing(config, store, None).0
}

/// Discover and incrementally scan all configured provider logs, also reporting whether
/// cursor metadata changed (e.g. a renamed file was migrated or a disappeared file was archived).
pub fn scan_all_with_pricing(
    config: &UsageLedgerConfig,
    store: &mut CursorStore,
    pricing: Option<&PricingCatalog>,
) -> (ScanStats, bool) {
    let mut stats = ScanStats::default();
    let mut store_dirty = false;
    let mut discovered = Vec::new();
    let mut seen_keys = HashSet::new();

    let codex_ok = discover_jsonl_files(
        &config.effective_codex_dir(),
        UsageProvider::Codex,
        config.max_dir_depth,
        &mut seen_keys,
        &mut discovered,
    );
    let claude_ok = discover_jsonl_files(
        &config.effective_claude_dir(),
        UsageProvider::Claude,
        config.max_dir_depth,
        &mut seen_keys,
        &mut discovered,
    );
    let antigravity_ok = discover_antigravity_files(config, &mut seen_keys, &mut discovered);
    let gemini_ok = discover_gemini_files(config, &mut seen_keys, &mut discovered);
    let opencode_ok = discover_opencode_files(config, &mut seen_keys, &mut discovered);
    let cursor_ok = discover_cursor_files(config, &mut seen_keys, &mut discovered);
    let grok_ok = discover_jsonl_files(
        &config.effective_grok_dir(),
        UsageProvider::Grok,
        config.max_dir_depth,
        &mut seen_keys,
        &mut discovered,
    );
    let pi_ok = discover_jsonl_files(
        &config.effective_pi_dir(),
        UsageProvider::Pi,
        config.max_dir_depth,
        &mut seen_keys,
        &mut discovered,
    );
    let omo_ok = discover_jsonl_files(
        &config.effective_omo_dir(),
        UsageProvider::Omo,
        config.max_dir_depth,
        &mut seen_keys,
        &mut discovered,
    );

    discovered.sort_by(|a, b| a.key.cmp(&b.key));
    stats.files_discovered = discovered.len();

    // Separate missing cursors whose provider root was cleanly scanned (or absent).
    // A transient permission or mount error keeps existing active cursors intact.
    let mut missing_keys = Vec::new();
    for (key, cursor) in &store.files {
        if seen_keys.contains(key) {
            continue;
        }
        let root_ok = match cursor.provider {
            Some(UsageProvider::Codex) => codex_ok,
            Some(UsageProvider::Claude) => claude_ok,
            Some(UsageProvider::Gemini) => gemini_ok,
            Some(UsageProvider::Antigravity) => antigravity_ok,
            Some(UsageProvider::OpenCode) => opencode_ok,
            Some(UsageProvider::Cursor) => cursor_ok,
            Some(UsageProvider::Grok) => grok_ok,
            Some(UsageProvider::Pi) => pi_ok,
            Some(UsageProvider::Omo) => omo_ok,
            _ => true,
        };
        if root_ok {
            missing_keys.push(key.clone());
        }
    }

    let mut missing_cursors: Vec<FileCursor> = Vec::with_capacity(missing_keys.len());
    for key in missing_keys {
        if let Some(cursor) = store.files.remove(&key) {
            missing_cursors.push(cursor);
        }
    }

    // Reconcile newly discovered paths against missing cursors (renamed files) and
    // previously archived cursors (files that reappeared) by `(dev, inode)` or `(head_len, head_hash)`
    // so rotated/renamed/re-scanned files are migrated without double-counting.
    for item in &discovered {
        if store.files.contains_key(&item.key) {
            continue;
        }
        let Some(probe) = probe_file_identity(&item.path, item.provider) else {
            continue;
        };

        if let Some(idx) = find_matching_cursor(&missing_cursors, &probe, &item.path) {
            let migrated = missing_cursors.swap_remove(idx);
            store.files.insert(item.key.clone(), migrated);
            store_dirty = true;
            continue;
        }

        if let Some(idx) = find_matching_cursor(&store.archived_files, &probe, &item.path) {
            let restored = store.archived_files.swap_remove(idx);
            store.files.insert(item.key.clone(), restored);
            store_dirty = true;
        }
    }

    // Any remaining missing cursors truly disappeared or rotated outside discovered roots.
    // Prune them from the active `files` map, but preserve their recorded events in
    // `store.archived_files` so historical usage totals survive log rotation and deletion.
    let mut archived_changed = false;
    for cursor in missing_cursors {
        stats.files_pruned += 1;
        store_dirty = true;
        if !cursor.events.is_empty() {
            archive_cursor_preserving_totals(&mut store.archived_files, cursor);
            archived_changed = true;
        }
    }
    if archived_changed {
        compact_archived_files(&mut store.archived_files, &store.files, pricing);
    }

    for item in &discovered {
        match item.format {
            FileFormat::Jsonl => scan_file(
                &item.key,
                &item.path,
                item.provider,
                config,
                store,
                &mut stats,
            ),
            FileFormat::GeminiJson => scan_whole_json_file(
                &item.key,
                &item.path,
                UsageProvider::Gemini,
                config,
                store,
                &mut stats,
                parse_gemini_chat_json,
            ),
            FileFormat::OpenCodeJson => scan_whole_json_file(
                &item.key,
                &item.path,
                UsageProvider::OpenCode,
                config,
                store,
                &mut stats,
                parse_opencode_message_file,
            ),
            FileFormat::OpenCodeSqlite => scan_sqlite_file(
                &item.key,
                &item.path,
                UsageProvider::OpenCode,
                store,
                &mut stats,
                scan_opencode_sqlite_db,
            ),
            FileFormat::AntigravitySqlite => scan_sqlite_file(
                &item.key,
                &item.path,
                UsageProvider::Antigravity,
                store,
                &mut stats,
                scan_antigravity_sqlite_db,
            ),
            FileFormat::CursorSqlite => scan_sqlite_file(
                &item.key,
                &item.path,
                UsageProvider::Cursor,
                store,
                &mut stats,
                scan_cursor_sqlite_db,
            ),
        }
    }

    (stats, store_dirty)
}

struct FileIdentityProbe {
    provider: UsageProvider,
    file_len: u64,
    inode: Option<u64>,
    dev: Option<u64>,
}

fn probe_file_identity(path: &Path, provider: UsageProvider) -> Option<FileIdentityProbe> {
    let metadata = std::fs::metadata(path).ok()?;
    let (inode, dev) = extract_file_identity(&metadata);
    Some(FileIdentityProbe {
        provider,
        file_len: metadata.len(),
        inode,
        dev,
    })
}

/// Maximum individual archived file cursors kept with full identity metadata for reappearance
/// matching. Older overflow entries are folded into a single compact per-(provider, day, model)
/// rollup cursor so historical totals survive rotation while cursor storage stays bounded.
const MAX_ARCHIVED_FILE_CURSORS: usize = 256;

/// Maximum per-(provider, day, model) rollup buckets retained inside the compacted archive entry
/// before older days collapse into per-(provider, model) all-time rollup rows.
const MAX_ARCHIVED_ROLLUP_BUCKETS: usize = 4096;

fn head_hash_matches(cursor: &FileCursor, path: &Path, opened: &mut Option<File>) -> bool {
    if cursor.head_len == 0 {
        return true;
    }
    let Some(expected_hash) = cursor.head_hash.as_deref() else {
        return false;
    };
    let file = match opened.as_mut() {
        Some(f) => f,
        None => {
            let Ok(f) = File::open(path) else {
                return false;
            };
            opened.insert(f)
        }
    };
    compute_head_hash(file, cursor.head_len).is_ok_and(|actual| actual == expected_hash)
}

fn find_matching_cursor(
    candidates: &[FileCursor],
    probe: &FileIdentityProbe,
    path: &Path,
) -> Option<usize> {
    let mut opened: Option<File> = None;

    // Pass 1: exact Unix `(dev, inode)` match for the same provider, verified against `head_hash`
    // whenever `head_len > 0` so fast inode reuse (e.g. ext4) can never hand an archived cursor's
    // history to an unrelated new file.
    if probe.inode.is_some() && probe.dev.is_some() {
        for (idx, cursor) in candidates.iter().enumerate() {
            if cursor.provider == Some(probe.provider)
                && cursor.inode == probe.inode
                && cursor.dev == probe.dev
                && probe.file_len >= cursor.offset
                && probe.file_len >= cursor.head_len
                && head_hash_matches(cursor, path, &mut opened)
            {
                return Some(idx);
            }
        }
    }

    // Pass 2: content prefix digest `(head_len, head_hash)` match for cross-filesystem moves or
    // platforms without stable inode/dev identifiers.
    for (idx, cursor) in candidates.iter().enumerate() {
        if cursor.provider != Some(probe.provider)
            || cursor.head_len == 0
            || probe.file_len < cursor.offset
            || probe.file_len < cursor.head_len
        {
            continue;
        }
        if head_hash_matches(cursor, path, &mut opened) {
            return Some(idx);
        }
    }

    None
}

fn is_rollup_archive_cursor(cursor: &FileCursor) -> bool {
    cursor.provider.is_none()
        && cursor.inode.is_none()
        && cursor.dev.is_none()
        && cursor.offset == 0
        && cursor.head_len == 0
}

fn add_token_counts(dst: &mut TokenCounts, src: &TokenCounts) {
    dst.input_tokens = dst.input_tokens.saturating_add(src.input_tokens);
    dst.cache_read_tokens = dst.cache_read_tokens.saturating_add(src.cache_read_tokens);
    dst.cache_write_tokens = dst
        .cache_write_tokens
        .saturating_add(src.cache_write_tokens);
    dst.cache_write_5m_tokens = match (dst.cache_write_5m_tokens, src.cache_write_5m_tokens) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    dst.cache_write_1h_tokens = match (dst.cache_write_1h_tokens, src.cache_write_1h_tokens) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    dst.output_tokens = dst.output_tokens.saturating_add(src.output_tokens);
    dst.reasoning_tokens = dst.reasoning_tokens.saturating_add(src.reasoning_tokens);
}

type RollupKey = (
    UsageProvider,
    Option<(chrono::NaiveDate, u32)>,
    String,
    bool,
);

fn fold_events_into_rollup(buckets: &mut BTreeMap<RollupKey, UsageEvent>, events: Vec<UsageEvent>) {
    for ev in events {
        let hour_slot = ev.timestamp.map(|ts| (ts.date_naive(), ts.hour()));
        let is_priced = ev.reported_cost_usd.is_some();
        let key = (ev.provider, hour_slot, ev.model.clone(), is_priced);
        match buckets.get_mut(&key) {
            Some(existing) => {
                add_token_counts(&mut existing.tokens, &ev.tokens);
                existing.reported_cost_usd =
                    match (existing.reported_cost_usd, ev.reported_cost_usd) {
                        (Some(a), Some(b)) => Some(a + b),
                        (Some(a), None) | (None, Some(a)) => Some(a),
                        (None, None) => None,
                    };
            }
            None => {
                let slot_ts = hour_slot.and_then(|(d, h)| {
                    d.and_hms_opt(h, 0, 0).map(|naive| {
                        chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
                            naive,
                            chrono::Utc,
                        )
                    })
                });
                buckets.insert(
                    key,
                    UsageEvent {
                        provider: ev.provider,
                        model: ev.model,
                        session_id: "archived-rollup".to_owned(),
                        dedup_key: None,
                        timestamp: slot_ts,
                        tokens: ev.tokens,
                        reported_cost_usd: ev.reported_cost_usd,
                    },
                );
            }
        }
    }

    // Hard cap on rollup bucket count: collapse oldest dated buckets into undated per-(provider,
    // model, priced) all-time rows if cardinality ever exceeds MAX_ARCHIVED_ROLLUP_BUCKETS.
    if buckets.len() > MAX_ARCHIVED_ROLLUP_BUCKETS {
        let overflow = buckets.len() - MAX_ARCHIVED_ROLLUP_BUCKETS;
        let oldest_keys: Vec<_> = buckets
            .keys()
            .filter(|(_, slot, _, _)| slot.is_some())
            .take(overflow)
            .cloned()
            .collect();
        for old_key in oldest_keys {
            if let Some(ev) = buckets.remove(&old_key) {
                let all_time_key = (old_key.0, None, old_key.2, old_key.3);
                match buckets.get_mut(&all_time_key) {
                    Some(existing) => {
                        add_token_counts(&mut existing.tokens, &ev.tokens);
                        existing.reported_cost_usd =
                            match (existing.reported_cost_usd, ev.reported_cost_usd) {
                                (Some(a), Some(b)) => Some(a + b),
                                (Some(a), None) | (None, Some(a)) => Some(a),
                                (None, None) => None,
                            };
                    }
                    None => {
                        buckets.insert(
                            all_time_key,
                            UsageEvent {
                                timestamp: None,
                                ..ev
                            },
                        );
                    }
                }
            }
        }
    }
}

fn compact_archived_files(
    archived: &mut Vec<FileCursor>,
    active_files: &BTreeMap<String, FileCursor>,
    pricing: Option<&PricingCatalog>,
) {
    let mut existing_rollup: Vec<UsageEvent> = Vec::new();
    let mut individual: Vec<FileCursor> = Vec::with_capacity(archived.len());
    for entry in archived.drain(..) {
        if entry.events.is_empty() {
            continue;
        }
        if is_rollup_archive_cursor(&entry) {
            existing_rollup.extend(entry.events);
        } else {
            individual.push(entry);
        }
    }

    let mut newly_evicted: Vec<UsageEvent> = Vec::new();
    if individual.len() > MAX_ARCHIVED_FILE_CURSORS {
        let evict_count = individual.len() - MAX_ARCHIVED_FILE_CURSORS;
        for evicted in individual.drain(..evict_count) {
            newly_evicted.extend(evicted.events);
        }
    }

    if !newly_evicted.is_empty() {
        // Deduplicate newly evicted events against active files, kept individual archived cursors,
        // and each other BEFORE folding so resumed/forked transcripts are never double-counted.
        let mut kept_dedup_keys: HashSet<String> = HashSet::new();
        for cursor in active_files.values().chain(individual.iter()) {
            for ev in &cursor.events {
                if let Some(key) = ev.dedup_key.as_deref() {
                    kept_dedup_keys.insert(key.to_owned());
                }
            }
        }

        let mut deduped_evicted: Vec<UsageEvent> = Vec::with_capacity(newly_evicted.len());
        let mut evicted_key_idx: BTreeMap<String, usize> = BTreeMap::new();
        for ev in newly_evicted {
            if let Some(key) = ev.dedup_key.as_deref() {
                if kept_dedup_keys.contains(key) {
                    continue;
                }
                if let Some(&idx) = evicted_key_idx.get(key) {
                    deduped_evicted[idx].merge_duplicate(&ev);
                    continue;
                }
                evicted_key_idx.insert(key.to_owned(), deduped_evicted.len());
            }
            deduped_evicted.push(ev);
        }

        // Freeze each evicted event's per-request effective USD cost before folding tokens so
        // summed rollup buckets never cross per-request pricing tiers or mix reported/estimated.
        for mut ev in deduped_evicted {
            let cost = match pricing {
                Some(cat) => {
                    calculate_cost_with_catalog(cat, &ev.model, &ev.tokens, ev.reported_cost_usd)
                }
                None => calculate_cost(&ev.model, &ev.tokens, ev.reported_cost_usd),
            };
            ev.reported_cost_usd = cost.effective_usd;
            existing_rollup.push(ev);
        }
    }

    if !existing_rollup.is_empty() {
        let mut buckets = BTreeMap::new();
        fold_events_into_rollup(&mut buckets, existing_rollup);
        individual.push(FileCursor {
            events: buckets.into_values().collect(),
            ..FileCursor::default()
        });
    }

    *archived = individual;
}

fn archive_cursor_preserving_totals(archived: &mut Vec<FileCursor>, cursor: FileCursor) {
    let duplicate_idx = archived.iter().position(|existing| {
        if is_rollup_archive_cursor(existing) || existing.provider != cursor.provider {
            return false;
        }
        // Only match by `(dev, inode)` when head digests do not disagree.
        let head_compatible = existing.head_len == 0
            || cursor.head_len == 0
            || (existing.head_len == cursor.head_len
                && existing.head_hash.is_some()
                && existing.head_hash == cursor.head_hash);
        if existing.inode.is_some()
            && existing.dev.is_some()
            && cursor.inode.is_some()
            && cursor.dev.is_some()
        {
            return head_compatible && existing.inode == cursor.inode && existing.dev == cursor.dev;
        }
        existing.head_len > 0
            && existing.head_len == cursor.head_len
            && existing.head_hash.is_some()
            && existing.head_hash == cursor.head_hash
            && existing.offset == cursor.offset
    });
    match duplicate_idx {
        Some(idx) => {
            if cursor.offset >= archived[idx].offset {
                archived[idx] = cursor;
            }
        }
        None => archived.push(cursor),
    }
}

/// Returns `true` when `root` was cleanly walked or does not exist (`NotFound`),
/// and `false` when `root` failed to read (e.g. transient permission/IO error).
fn discover_jsonl_files(
    root: &Path,
    provider: UsageProvider,
    max_depth: usize,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
    let root_meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage log root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon.clone());

    let mut stack = vec![(root_canon.clone(), 0usize)];
    let mut root_read_ok = true;
    while let Some((dir, depth)) = stack.pop() {
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) => {
                if depth == 0 {
                    tracing::debug!(error = %err, "failed to read usage log root; keeping existing cursors");
                    root_read_ok = false;
                }
                continue;
            }
        };

        let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);

        for entry in entries {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();

            if file_type.is_symlink() {
                let Ok(target) = std::fs::canonicalize(&path) else {
                    continue;
                };
                if !target.starts_with(&root_canon) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&target) else {
                    continue;
                };
                if target_meta.is_dir() {
                    // Skip symlinked directories to prevent cycles and duplicate subtree walks.
                    continue;
                }
                if target_meta.is_file() && is_jsonl_file(&target) {
                    let key = target.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: target,
                            provider,
                            format: FileFormat::Jsonl,
                        });
                    }
                }
            } else if file_type.is_dir() && depth < max_depth {
                let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                if visited_dirs.insert(dir_canon.clone()) {
                    stack.push((dir_canon, depth + 1));
                }
            } else if file_type.is_file() && is_jsonl_file(&path) {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                let key = canon.to_string_lossy().into_owned();
                if seen_keys.insert(key.clone()) {
                    out.push(DiscoveredFile {
                        key,
                        path: canon,
                        provider,
                        format: FileFormat::Jsonl,
                    });
                }
            }
        }
    }
    root_read_ok
}

fn is_jsonl_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
}

fn is_json_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

fn is_db_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
}

fn is_opencode_db_name(name: &str) -> bool {
    name.starts_with("opencode") && name.ends_with(".db")
}

fn is_in_conversations_dir(path: &Path, root_canon: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root_canon) else {
        return false;
    };
    rel.parent()
        .and_then(|p| p.file_name())
        .is_some_and(|name| name == "conversations")
}

fn discover_antigravity_root(
    root: &Path,
    max_depth: usize,
    allow_jsonl: bool,
    require_conversations_dir_for_db: bool,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
    let root_meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat antigravity root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon.clone());
    let mut stack = vec![(root_canon.clone(), 0usize)];
    let mut root_read_ok = true;

    while let Some((dir, depth)) = stack.pop() {
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) => {
                if depth == 0 {
                    tracing::debug!(error = %err, "failed to read antigravity root; keeping existing cursors");
                    root_read_ok = false;
                }
                continue;
            }
        };

        let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);

        for entry in entries {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();

            let classify = |candidate: &Path| -> Option<FileFormat> {
                if allow_jsonl && is_jsonl_file(candidate) {
                    Some(FileFormat::Jsonl)
                } else if is_db_file(candidate)
                    && (!require_conversations_dir_for_db
                        || is_in_conversations_dir(candidate, &root_canon))
                {
                    Some(FileFormat::AntigravitySqlite)
                } else {
                    None
                }
            };

            if file_type.is_symlink() {
                let Ok(target) = std::fs::canonicalize(&path) else {
                    continue;
                };
                if !target.starts_with(&root_canon) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&target) else {
                    continue;
                };
                if target_meta.is_dir() || !target_meta.is_file() {
                    continue;
                }
                if let Some(format) = classify(&target) {
                    let key = target.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: target,
                            provider: UsageProvider::Antigravity,
                            format,
                        });
                    }
                }
            } else if file_type.is_dir() && depth < max_depth {
                let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                if visited_dirs.insert(dir_canon.clone()) {
                    stack.push((dir_canon, depth + 1));
                }
            } else if file_type.is_file() {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                if let Some(format) = classify(&canon) {
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
                            provider: UsageProvider::Antigravity,
                            format,
                        });
                    }
                }
            }
        }
    }

    root_read_ok
}

fn discover_antigravity_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
    if let Some(explicit) = config.antigravity_logs_dir.as_deref() {
        return discover_antigravity_root(
            explicit,
            config.max_dir_depth,
            true,
            false,
            seen_keys,
            out,
        );
    }

    let mut ok = true;
    // 1. `<home_dir>/.antigravity` (JSONL and `.db` conversation DBs).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".antigravity"),
        config.max_dir_depth,
        true,
        false,
        seen_keys,
        out,
    );
    // 2. `<home_dir>/.gemini/antigravity` (JSONL + `conversations/*.db`).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".gemini").join("antigravity"),
        config.max_dir_depth,
        true,
        true,
        seen_keys,
        out,
    );
    // 3. `<home_dir>/.gemini/antigravity-cli` (JSONL + `conversations/*.db`).
    ok &= discover_antigravity_root(
        &config.home_dir.join(".gemini").join("antigravity-cli"),
        config.max_dir_depth,
        true,
        true,
        seen_keys,
        out,
    );
    // 4. Per-instance ACP profiles under `<data_dir>/providers/antigravity/**/conversations/*.db`.
    if let Some(data_dir) = config.data_dir.as_deref() {
        ok &= discover_antigravity_root(
            &data_dir.join("providers").join("antigravity"),
            config.max_dir_depth,
            false,
            true,
            seen_keys,
            out,
        );
    }
    ok
}

fn is_gemini_session_json_path(path: &Path, root_canon: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root_canon) else {
        return false;
    };
    rel.parent().is_some_and(|parent| {
        parent.components().any(|comp| {
            let name = comp.as_os_str();
            name == "chats" || name == "sessions"
        })
    })
}

fn discover_gemini_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
    let root = config.effective_gemini_dir();
    let root_meta = match std::fs::metadata(&root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat gemini usage root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let skip_antigravity_subdir = config.antigravity_logs_dir.is_none();
    let allow_all_json = config.gemini_logs_dir.is_some();

    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon.clone());
    let mut stack = vec![(root_canon.clone(), 0usize)];
    let mut root_read_ok = true;

    while let Some((dir, depth)) = stack.pop() {
        let read_dir = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) => {
                if depth == 0 {
                    tracing::debug!(error = %err, "failed to read gemini usage root; keeping existing cursors");
                    root_read_ok = false;
                }
                continue;
            }
        };

        let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);

        for entry in entries {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();

            if depth == 0
                && skip_antigravity_subdir
                && (entry.file_name() == "antigravity" || entry.file_name() == "antigravity-cli")
            {
                continue;
            }

            if file_type.is_symlink() {
                let Ok(target) = std::fs::canonicalize(&path) else {
                    continue;
                };
                if !target.starts_with(&root_canon) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&target) else {
                    continue;
                };
                if target_meta.is_dir() || !target_meta.is_file() {
                    continue;
                }
                let format = if is_jsonl_file(&target) {
                    Some(FileFormat::Jsonl)
                } else if is_json_file(&target)
                    && (allow_all_json || is_gemini_session_json_path(&target, &root_canon))
                {
                    Some(FileFormat::GeminiJson)
                } else {
                    None
                };
                if let Some(format) = format {
                    let key = target.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: target,
                            provider: UsageProvider::Gemini,
                            format,
                        });
                    }
                }
            } else if file_type.is_dir() && depth < config.max_dir_depth {
                let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                if visited_dirs.insert(dir_canon.clone()) {
                    stack.push((dir_canon, depth + 1));
                }
            } else if file_type.is_file() {
                let canon = std::fs::canonicalize(&path).unwrap_or(path);
                let format = if is_jsonl_file(&canon) {
                    Some(FileFormat::Jsonl)
                } else if is_json_file(&canon)
                    && (allow_all_json || is_gemini_session_json_path(&canon, &root_canon))
                {
                    Some(FileFormat::GeminiJson)
                } else {
                    None
                };
                if let Some(format) = format {
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
                            provider: UsageProvider::Gemini,
                            format,
                        });
                    }
                }
            }
        }
    }

    root_read_ok
}

fn discover_opencode_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
    let root = config.effective_opencode_dir();
    let root_meta = match std::fs::metadata(&root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat opencode data dir; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let mut root_ok = true;

    // 1. SQLite databases matching `opencode*.db` directly in `<opencode_dir>`.
    match std::fs::read_dir(&root_canon) {
        Ok(rd) => {
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !is_opencode_db_name(&name) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if file_type.is_symlink() {
                    let Ok(target) = std::fs::canonicalize(&path) else {
                        continue;
                    };
                    if !target.starts_with(&root_canon) {
                        continue;
                    }
                    let Ok(target_meta) = std::fs::metadata(&target) else {
                        continue;
                    };
                    if target_meta.is_file() {
                        let key = target.to_string_lossy().into_owned();
                        if seen_keys.insert(key.clone()) {
                            out.push(DiscoveredFile {
                                key,
                                path: target,
                                provider: UsageProvider::OpenCode,
                                format: FileFormat::OpenCodeSqlite,
                            });
                        }
                    }
                } else if file_type.is_file() {
                    let canon = std::fs::canonicalize(&path).unwrap_or(path);
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
                            provider: UsageProvider::OpenCode,
                            format: FileFormat::OpenCodeSqlite,
                        });
                    }
                }
            }
        }
        Err(err) => {
            tracing::debug!(error = %err, "failed to read opencode data dir; keeping existing cursors");
            root_ok = false;
        }
    }

    // 2. Legacy JSON files under `<opencode_dir>/storage/message/**/*.json`.
    let legacy_root = root_canon.join("storage").join("message");
    match std::fs::metadata(&legacy_root) {
        Ok(meta) if meta.is_dir() => {
            let legacy_canon =
                std::fs::canonicalize(&legacy_root).unwrap_or_else(|_| legacy_root.clone());
            if legacy_canon.starts_with(&root_canon) {
                let mut visited_dirs = HashSet::new();
                visited_dirs.insert(legacy_canon.clone());
                let mut stack = vec![(legacy_canon, 0usize)];
                while let Some((dir, depth)) = stack.pop() {
                    let read_dir = match std::fs::read_dir(&dir) {
                        Ok(rd) => rd,
                        Err(err) => {
                            if depth == 0 {
                                tracing::debug!(error = %err, "failed to read opencode legacy message dir");
                                root_ok = false;
                            }
                            continue;
                        }
                    };
                    let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
                    entries.sort_by_key(std::fs::DirEntry::file_name);
                    for entry in entries {
                        let Ok(file_type) = entry.file_type() else {
                            continue;
                        };
                        let path = entry.path();
                        if file_type.is_symlink() {
                            let Ok(target) = std::fs::canonicalize(&path) else {
                                continue;
                            };
                            if !target.starts_with(&root_canon) {
                                continue;
                            }
                            let Ok(target_meta) = std::fs::metadata(&target) else {
                                continue;
                            };
                            if target_meta.is_file() && is_json_file(&target) {
                                let key = target.to_string_lossy().into_owned();
                                if seen_keys.insert(key.clone()) {
                                    out.push(DiscoveredFile {
                                        key,
                                        path: target,
                                        provider: UsageProvider::OpenCode,
                                        format: FileFormat::OpenCodeJson,
                                    });
                                }
                            }
                        } else if file_type.is_dir() && depth < config.max_dir_depth {
                            let dir_canon = std::fs::canonicalize(&path).unwrap_or(path);
                            if visited_dirs.insert(dir_canon.clone()) {
                                stack.push((dir_canon, depth + 1));
                            }
                        } else if file_type.is_file() && is_json_file(&path) {
                            let canon = std::fs::canonicalize(&path).unwrap_or(path);
                            let key = canon.to_string_lossy().into_owned();
                            if seen_keys.insert(key.clone()) {
                                out.push(DiscoveredFile {
                                    key,
                                    path: canon,
                                    provider: UsageProvider::OpenCode,
                                    format: FileFormat::OpenCodeJson,
                                });
                            }
                        }
                    }
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {}
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat opencode legacy storage dir");
            root_ok = false;
        }
    }

    root_ok
}

fn discover_cursor_files(
    config: &UsageLedgerConfig,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
    let root = config.effective_cursor_dir();
    if config.cursor_logs_dir.is_some() {
        let ok = discover_jsonl_files(
            &root,
            UsageProvider::Cursor,
            config.max_dir_depth,
            seen_keys,
            out,
        );
        let acp_ok =
            discover_cursor_acp_store_dbs(&root.join("acp-sessions"), &root, seen_keys, out);
        return ok && acp_ok;
    }

    let root_meta = match std::fs::metadata(&root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat cursor usage root; keeping existing cursors");
            return false;
        }
    };
    if !root_meta.is_dir() {
        return false;
    }

    let root_canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let mut ok = true;

    // Scan direct `.jsonl` files in `<home>/.cursor/`.
    match std::fs::read_dir(&root_canon) {
        Ok(rd) => {
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if file_type.is_symlink() {
                    let Ok(target) = std::fs::canonicalize(&path) else {
                        continue;
                    };
                    if !target.starts_with(&root_canon) {
                        continue;
                    }
                    let Ok(target_meta) = std::fs::metadata(&target) else {
                        continue;
                    };
                    if target_meta.is_file() && is_jsonl_file(&target) {
                        let key = target.to_string_lossy().into_owned();
                        if seen_keys.insert(key.clone()) {
                            out.push(DiscoveredFile {
                                key,
                                path: target,
                                provider: UsageProvider::Cursor,
                                format: FileFormat::Jsonl,
                            });
                        }
                    }
                } else if file_type.is_file() && is_jsonl_file(&path) {
                    let canon = std::fs::canonicalize(&path).unwrap_or(path);
                    let key = canon.to_string_lossy().into_owned();
                    if seen_keys.insert(key.clone()) {
                        out.push(DiscoveredFile {
                            key,
                            path: canon,
                            provider: UsageProvider::Cursor,
                            format: FileFormat::Jsonl,
                        });
                    }
                }
            }
        }
        Err(err) => {
            tracing::debug!(error = %err, "failed to read cursor usage root; keeping existing cursors");
            ok = false;
        }
    }

    // Recursively scan `<home>/.cursor/usage` and `<home>/.cursor/sessions` only,
    // avoiding unrelated high-churn directories like `extensions/`.
    for sub in ["usage", "sessions"] {
        let sub_path = root_canon.join(sub);
        if let Ok(sub_meta) = std::fs::symlink_metadata(&sub_path)
            && sub_meta.file_type().is_symlink()
        {
            continue;
        }
        ok &= discover_jsonl_files(
            &sub_path,
            UsageProvider::Cursor,
            config.max_dir_depth,
            seen_keys,
            out,
        );
    }

    // Discover `<home>/.cursor/acp-sessions/*/store.db` SQLite databases.
    ok &= discover_cursor_acp_store_dbs(
        &root_canon.join("acp-sessions"),
        &root_canon,
        seen_keys,
        out,
    );

    ok
}

fn discover_cursor_acp_store_dbs(
    acp_dir: &Path,
    boundary_root: &Path,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredFile>,
) -> bool {
    let boundary_canon =
        std::fs::canonicalize(boundary_root).unwrap_or_else(|_| boundary_root.to_path_buf());
    match std::fs::symlink_metadata(acp_dir) {
        Ok(meta) if meta.file_type().is_symlink() => return true,
        Ok(meta) if meta.is_dir() => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Ok(_) => return true,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat cursor acp-sessions dir");
            return false;
        }
    }

    let read_dir = match std::fs::read_dir(acp_dir) {
        Ok(rd) => rd,
        Err(err) => {
            tracing::debug!(error = %err, "failed to read cursor acp-sessions dir");
            return false;
        }
    };

    let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let store_path = entry.path().join("store.db");
        let Ok(store_meta) = std::fs::symlink_metadata(&store_path) else {
            continue;
        };
        if store_meta.file_type().is_symlink() {
            let Ok(target) = std::fs::canonicalize(&store_path) else {
                continue;
            };
            if !target.starts_with(&boundary_canon) {
                continue;
            }
            if std::fs::metadata(&target).is_ok_and(|m| m.is_file()) {
                let key = target.to_string_lossy().into_owned();
                if seen_keys.insert(key.clone()) {
                    out.push(DiscoveredFile {
                        key,
                        path: target,
                        provider: UsageProvider::Cursor,
                        format: FileFormat::CursorSqlite,
                    });
                }
            }
        } else if store_meta.is_file() {
            let canon = std::fs::canonicalize(&store_path).unwrap_or(store_path);
            let key = canon.to_string_lossy().into_owned();
            if seen_keys.insert(key.clone()) {
                out.push(DiscoveredFile {
                    key,
                    path: canon,
                    provider: UsageProvider::Cursor,
                    format: FileFormat::CursorSqlite,
                });
            }
        }
    }

    true
}

fn scan_file(
    key: &str,
    path: &Path,
    provider: UsageProvider,
    config: &UsageLedgerConfig,
    store: &mut CursorStore,
    stats: &mut ScanStats,
) {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            tracing::debug!(error = %err, "failed to open usage log file; skipping");
            return;
        }
    };
    let metadata = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage log file; skipping");
            return;
        }
    };

    let file_len = metadata.len();
    let (modified_secs, modified_nanos, fallback_mtime) = extract_mtime(&metadata);
    let (current_inode, current_dev) = extract_file_identity(&metadata);

    let existed = store.files.contains_key(key);
    let cursor = store.files.entry(key.to_owned()).or_default();
    cursor.provider = Some(provider);

    if existed
        && file_len == cursor.offset
        && cursor.modified_secs.is_some()
        && cursor.modified_secs == modified_secs
        && cursor.modified_nanos == modified_nanos
        && cursor.inode == current_inode
        && cursor.dev == current_dev
    {
        stats.files_skipped_unchanged += 1;
        return;
    }

    let mut needs_reset = false;
    if existed {
        let identity_changed = cursor.inode.is_some()
            && current_inode.is_some()
            && (cursor.inode != current_inode || cursor.dev != current_dev);

        if file_len < cursor.offset || identity_changed {
            needs_reset = true;
        } else if cursor.head_len > 0 {
            needs_reset = file_len < cursor.head_len
                || match compute_head_hash(&mut file, cursor.head_len) {
                    Ok(hash) => cursor.head_hash.as_deref() != Some(hash.as_str()),
                    Err(_) => true,
                };
        }
    }

    if needs_reset {
        cursor.offset = 0;
        cursor.head_len = 0;
        cursor.head_hash = None;
        cursor.parser = FileParserState::default();
        cursor.events.clear();
        stats.files_reset_rotated += 1;
    }

    stats.files_scanned += 1;

    if file.seek(SeekFrom::Start(cursor.offset)).is_err() {
        return;
    }

    let session_fallback = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("unknown")
        .to_owned();

    let mut reader = BufReader::with_capacity(READER_BUFFER_CAPACITY, &mut file);
    let mut line_buf = Vec::new();
    let mut bytes_read_this_scan: u64 = 0;
    let mut dedup_index = if matches!(
        provider,
        UsageProvider::Claude
            | UsageProvider::Gemini
            | UsageProvider::Antigravity
            | UsageProvider::Cursor
            | UsageProvider::Grok
            | UsageProvider::Pi
            | UsageProvider::Omo
    ) {
        Some(cursor.build_dedup_index())
    } else {
        None
    };

    while bytes_read_this_scan < config.max_bytes_per_file_per_scan {
        let read_outcome = match read_next_line_bounded(
            &mut reader,
            &mut line_buf,
            config.max_line_bytes,
            config.max_bytes_per_file_per_scan,
            bytes_read_this_scan,
        ) {
            Ok(outcome) => outcome,
            Err(err) => {
                tracing::debug!(error = %err, "error reading usage log file; stopping pass");
                break;
            }
        };

        match read_outcome {
            LineRead::Eof | LineRead::BudgetExceeded => break,
            LineRead::PartialTrailing => {
                stats.partial_trailing_files += 1;
                break;
            }
            LineRead::Oversized { bytes } => {
                cursor.offset = cursor.offset.saturating_add(bytes);
                bytes_read_this_scan = bytes_read_this_scan.saturating_add(bytes);
                stats.bytes_read = stats.bytes_read.saturating_add(bytes);
                stats.oversized_lines_skipped += 1;
            }
            LineRead::Line { bytes } => {
                cursor.offset = cursor.offset.saturating_add(bytes);
                bytes_read_this_scan = bytes_read_this_scan.saturating_add(bytes);
                stats.bytes_read = stats.bytes_read.saturating_add(bytes);

                let trimmed = line_buf.trim_ascii();
                if trimmed.is_empty() {
                    continue;
                }

                let value: Value = match serde_json::from_slice(trimmed) {
                    Ok(val) => val,
                    Err(_) => {
                        stats.malformed_lines_skipped += 1;
                        continue;
                    }
                };

                let maybe_event = match provider {
                    UsageProvider::Codex => parse_codex_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    ),
                    UsageProvider::Claude => parse_claude_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    ),
                    UsageProvider::Gemini => parse_gemini_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    ),
                    UsageProvider::Antigravity => parse_antigravity_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    ),
                    UsageProvider::Cursor => parse_cursor_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    ),
                    UsageProvider::Grok => parse_grok_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    ),
                    UsageProvider::Pi | UsageProvider::Omo => {
                        parse_pi_line(&value, &mut cursor.parser, provider, &session_fallback)
                    }
                    UsageProvider::OpenCode | UsageProvider::Other => None,
                };

                if let Some(event) = maybe_event {
                    let added = match dedup_index.as_mut() {
                        Some(index) => cursor.upsert_event_indexed(event, index),
                        None => cursor.upsert_event(event),
                    };
                    if added {
                        stats.events_added += 1;
                    }
                }
            }
        }
    }

    drop(reader);

    cursor.file_len = file_len;
    cursor.inode = current_inode;
    cursor.dev = current_dev;
    cursor.modified_secs = modified_secs;
    cursor.modified_nanos = modified_nanos;

    let target_head_len = cursor.offset.min(HEAD_HASH_MAX_BYTES as u64);
    if target_head_len > cursor.head_len
        && let Ok(hash) = compute_head_hash(&mut file, target_head_len)
    {
        cursor.head_len = target_head_len;
        cursor.head_hash = Some(hash);
    }
}

fn scan_whole_json_file<F>(
    key: &str,
    path: &Path,
    provider: UsageProvider,
    config: &UsageLedgerConfig,
    store: &mut CursorStore,
    stats: &mut ScanStats,
    parse_fn: F,
) where
    F: Fn(&Value, &str, Option<DateTime<Utc>>) -> Vec<UsageEvent>,
{
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            tracing::debug!(error = %err, "failed to open usage JSON file; skipping");
            return;
        }
    };
    let metadata = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage JSON file; skipping");
            return;
        }
    };

    let file_len = metadata.len();
    let (modified_secs, modified_nanos, fallback_mtime) = extract_mtime(&metadata);
    let (current_inode, current_dev) = extract_file_identity(&metadata);

    let existed = store.files.contains_key(key);
    let cursor = store.files.entry(key.to_owned()).or_default();
    cursor.provider = Some(provider);

    if existed
        && file_len == cursor.file_len
        && cursor.modified_secs.is_some()
        && cursor.modified_secs == modified_secs
        && cursor.modified_nanos == modified_nanos
        && cursor.inode == current_inode
        && cursor.dev == current_dev
    {
        stats.files_skipped_unchanged += 1;
        return;
    }

    if file_len > config.max_bytes_per_file_per_scan {
        stats.oversized_lines_skipped += 1;
        cursor.offset = file_len;
        cursor.file_len = file_len;
        cursor.inode = current_inode;
        cursor.dev = current_dev;
        cursor.modified_secs = modified_secs;
        cursor.modified_nanos = modified_nanos;
        return;
    }

    let mut bytes = Vec::with_capacity(usize::try_from(file_len).unwrap_or(0));
    if let Err(err) = file.read_to_end(&mut bytes) {
        tracing::debug!(error = %err, "failed to read usage JSON file; skipping");
        return;
    }

    stats.files_scanned += 1;
    stats.bytes_read = stats.bytes_read.saturating_add(bytes.len() as u64);

    let session_fallback = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("unknown");

    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => {
            let parsed = parse_fn(&value, session_fallback, fallback_mtime);
            let added = replace_cursor_events_deduped(cursor, parsed);
            stats.events_added = stats.events_added.saturating_add(added);
        }
        Err(_) => {
            stats.malformed_lines_skipped += 1;
            cursor.events.clear();
        }
    }

    cursor.offset = file_len;
    cursor.file_len = file_len;
    cursor.inode = current_inode;
    cursor.dev = current_dev;
    cursor.modified_secs = modified_secs;
    cursor.modified_nanos = modified_nanos;
}

fn scan_sqlite_file<F>(
    key: &str,
    path: &Path,
    provider: UsageProvider,
    store: &mut CursorStore,
    stats: &mut ScanStats,
    scan_fn: F,
) where
    F: Fn(&Path, Option<DateTime<Utc>>) -> Result<Vec<UsageEvent>, String>,
{
    let metadata = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage sqlite db; skipping");
            return;
        }
    };

    let file_len = metadata.len();
    let (modified_secs, modified_nanos, fallback_mtime) = extract_mtime(&metadata);
    let (current_inode, current_dev) = extract_file_identity(&metadata);
    let wal_stamp = sqlite_wal_stamp(path);

    let existed = store.files.contains_key(key);
    let cursor = store.files.entry(key.to_owned()).or_default();
    cursor.provider = Some(provider);

    if existed
        && file_len == cursor.file_len
        && cursor.modified_secs.is_some()
        && cursor.modified_secs == modified_secs
        && cursor.modified_nanos == modified_nanos
        && cursor.inode == current_inode
        && cursor.dev == current_dev
        && cursor.head_hash.as_deref() == Some(wal_stamp.as_str())
    {
        stats.files_skipped_unchanged += 1;
        return;
    }

    let parsed = match scan_fn(path, fallback_mtime) {
        Ok(events) => events,
        Err(err) => {
            tracing::debug!(error = %err, "skipping unreadable/invalid usage sqlite db");
            return;
        }
    };

    stats.files_scanned += 1;
    stats.bytes_read = stats.bytes_read.saturating_add(file_len);
    let added = replace_cursor_events_deduped(cursor, parsed);
    stats.events_added = stats.events_added.saturating_add(added);

    cursor.offset = file_len;
    cursor.file_len = file_len;
    cursor.inode = current_inode;
    cursor.dev = current_dev;
    cursor.modified_secs = modified_secs;
    cursor.modified_nanos = modified_nanos;
    cursor.head_hash = Some(wal_stamp);
}

fn sqlite_wal_stamp(db_path: &Path) -> String {
    let mut wal_os = db_path.as_os_str().to_os_string();
    wal_os.push("-wal");
    let wal_path = PathBuf::from(wal_os);
    match std::fs::metadata(&wal_path) {
        Ok(meta) => {
            let wal_len = meta.len();
            let (secs, nanos, _) = extract_mtime(&meta);
            let mut hasher = Sha256::new();
            if wal_len > 0
                && let Ok(mut file) = File::open(&wal_path)
            {
                let mut head = [0u8; 64];
                if let Ok(n) = file.read(&mut head) {
                    hasher.update(&head[..n]);
                }
                if wal_len > 64 {
                    let tail_start = wal_len.saturating_sub(256);
                    if file.seek(SeekFrom::Start(tail_start)).is_ok() {
                        let mut tail = [0u8; 256];
                        if let Ok(n) = file.read(&mut tail) {
                            hasher.update(&tail[..n]);
                        }
                    }
                }
            }
            let digest = hasher.finalize();
            let mut hex = String::with_capacity(16);
            for byte in &digest[..8] {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            format!("sqlite-wal:{wal_len}:{secs:?}:{nanos:?}:{hex}")
        }
        Err(_) => "sqlite-wal:none".to_owned(),
    }
}

fn replace_cursor_events_deduped(cursor: &mut FileCursor, incoming: Vec<UsageEvent>) -> usize {
    let mut prev_keys = HashSet::new();
    let mut prev_unkeyed: usize = 0;
    for ev in &cursor.events {
        if let Some(k) = ev.dedup_key.as_deref() {
            prev_keys.insert(k.to_owned());
        } else {
            prev_unkeyed += 1;
        }
    }

    let mut fresh = FileCursor::default();
    let mut dedup_index = fresh.build_dedup_index();
    for ev in incoming {
        fresh.upsert_event_indexed(ev, &mut dedup_index);
    }

    let mut new_keyed: usize = 0;
    let mut new_unkeyed: usize = 0;
    for ev in &fresh.events {
        if let Some(k) = ev.dedup_key.as_deref() {
            if !prev_keys.contains(k) {
                new_keyed += 1;
            }
        } else {
            new_unkeyed += 1;
        }
    }

    cursor.events = fresh.events;
    new_keyed.saturating_add(new_unkeyed.saturating_sub(prev_unkeyed))
}

fn read_next_line_bounded<R: BufRead>(
    reader: &mut R,
    line_buf: &mut Vec<u8>,
    max_line_bytes: usize,
    max_bytes_per_scan: u64,
    bytes_read_this_scan: u64,
) -> std::io::Result<LineRead> {
    line_buf.clear();
    let enforce_budget = bytes_read_this_scan > 0;
    let budget_left = max_bytes_per_scan.saturating_sub(bytes_read_this_scan);
    let max_line_u64 = max_line_bytes as u64;

    let mut total_line_bytes: u64 = 0;
    let mut oversized = false;

    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };

        if available.is_empty() {
            return if total_line_bytes == 0 {
                Ok(LineRead::Eof)
            } else {
                Ok(LineRead::PartialTrailing)
            };
        }

        let newline_pos = available.iter().position(|&b| b == b'\n');
        let chunk_len = match newline_pos {
            Some(pos) => pos + 1,
            None => available.len(),
        };
        let next_total = total_line_bytes.saturating_add(chunk_len as u64);

        if enforce_budget && next_total > budget_left {
            line_buf.clear();
            return Ok(LineRead::BudgetExceeded);
        }

        if !oversized && next_total > max_line_u64 {
            oversized = true;
            line_buf.clear();
        }

        if !oversized {
            line_buf.extend_from_slice(&available[..chunk_len]);
        }

        reader.consume(chunk_len);
        total_line_bytes = next_total;

        if newline_pos.is_some() {
            return if oversized {
                Ok(LineRead::Oversized {
                    bytes: total_line_bytes,
                })
            } else {
                Ok(LineRead::Line {
                    bytes: total_line_bytes,
                })
            };
        }
    }
}

fn extract_mtime(
    metadata: &std::fs::Metadata,
) -> (Option<i64>, Option<u32>, Option<DateTime<Utc>>) {
    match metadata.modified() {
        Ok(system_time) => {
            let dt: DateTime<Utc> = system_time.into();
            (
                Some(dt.timestamp()),
                Some(dt.timestamp_subsec_nanos()),
                Some(dt),
            )
        }
        Err(_) => (None, None, None),
    }
}

#[cfg(unix)]
fn extract_file_identity(metadata: &std::fs::Metadata) -> (Option<u64>, Option<u64>) {
    use std::os::unix::fs::MetadataExt;
    (Some(metadata.ino()), Some(metadata.dev()))
}

#[cfg(not(unix))]
fn extract_file_identity(_metadata: &std::fs::Metadata) -> (Option<u64>, Option<u64>) {
    (None, None)
}

fn parse_codex_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let record_type = value.get("type").and_then(Value::as_str)?;
    let payload = value.get("payload");

    match record_type {
        "session_meta" => {
            if parser.saw_session_meta {
                // Ancestor session_meta copied into a forked/subagent rollout must not
                // overwrite the child rollout's session_id.
                if parser.last_model.is_none()
                    && let Some(model) = payload
                        .and_then(|p| p.get("model"))
                        .or_else(|| value.get("model"))
                        .and_then(non_empty_str)
                {
                    parser.last_model = Some(model.to_owned());
                }
                return None;
            }

            parser.saw_session_meta = true;
            if let Some(id) = payload
                .and_then(|p| p.get("id"))
                .or_else(|| value.get("id"))
                .and_then(non_empty_str)
            {
                parser.session_id = Some(id.to_owned());
            }
            if let Some(model) = payload
                .and_then(|p| p.get("model"))
                .or_else(|| value.get("model"))
                .and_then(non_empty_str)
            {
                parser.last_model = Some(model.to_owned());
            }
            if is_codex_fork_or_subagent_meta(value, payload) {
                parser.suppress_fork_copies = true;
                parser.fork_copy_anchor_ms = extract_codex_timestamp_ms(value, payload);
            }
            None
        }
        "turn_context" => {
            if let Some(model) = payload
                .and_then(|p| p.get("model"))
                .or_else(|| value.get("model"))
                .and_then(non_empty_str)
            {
                parser.last_model = Some(model.to_owned());
            }
            if parser.session_id.is_none()
                && let Some(sid) = payload
                    .and_then(get_session_id_field)
                    .or_else(|| get_session_id_field(value))
            {
                parser.session_id = Some(sid.to_owned());
            }
            None
        }
        "event_msg" | "token_count" => {
            let info = if record_type == "event_msg" {
                let p = payload?;
                if p.get("type").and_then(Value::as_str) != Some("token_count") {
                    return None;
                }
                p.get("info")?
            } else {
                value
                    .get("info")
                    .or_else(|| payload.and_then(|p| p.get("info")))?
            };

            let info_obj = info.as_object()?;

            let model = info_obj
                .get("model")
                .or_else(|| payload.and_then(|p| p.get("model")))
                .or_else(|| value.get("model"))
                .and_then(non_empty_str)
                .map(|m| {
                    parser.last_model = Some(m.to_owned());
                    m.to_owned()
                })
                .or_else(|| parser.last_model.clone())
                .unwrap_or_else(|| "unknown".to_owned());

            let session_id = payload
                .and_then(get_session_id_field)
                .or_else(|| get_session_id_field(value))
                .map(|sid| {
                    if parser.session_id.is_none() {
                        parser.session_id = Some(sid.to_owned());
                    }
                    sid.to_owned()
                })
                .or_else(|| parser.session_id.clone())
                .unwrap_or_else(|| session_fallback.to_owned());

            let total_usage =
                parse_optional_codex_totals(info_obj, "total_token_usage", "totalTokenUsage")
                    .ok()?;
            let last_usage =
                parse_optional_codex_totals(info_obj, "last_token_usage", "lastTokenUsage").ok()?;

            let event_ts_ms = extract_codex_timestamp_ms(value, payload);
            if parser.suppress_fork_copies {
                let ended = match (parser.fork_copy_anchor_ms, event_ts_ms) {
                    (Some(anchor), Some(ev_ms)) => {
                        ev_ms.saturating_sub(anchor) >= CODEX_FORK_BURST_WINDOW_MS
                    }
                    _ => false,
                };
                if ended {
                    parser.suppress_fork_copies = false;
                    parser.fork_copy_anchor_ms = None;
                } else {
                    if let Some(ev_ms) = event_ts_ms {
                        parser.fork_copy_anchor_ms = Some(match parser.fork_copy_anchor_ms {
                            Some(anchor) => anchor.max(ev_ms),
                            None => ev_ms,
                        });
                    }
                    if let Some(total) = total_usage {
                        parser.last_codex_totals = Some(total);
                    }
                    return None;
                }
            }

            let delta = if let Some(total) = total_usage {
                let computed = match parser.last_codex_totals {
                    Some(prev) if prev == total => return None,
                    Some(prev)
                        if total.input_tokens >= prev.input_tokens
                            && total.cached_input_tokens >= prev.cached_input_tokens
                            && total.output_tokens >= prev.output_tokens
                            && total.reasoning_output_tokens >= prev.reasoning_output_tokens =>
                    {
                        CodexCumulativeTotals {
                            input_tokens: total.input_tokens - prev.input_tokens,
                            cached_input_tokens: total.cached_input_tokens
                                - prev.cached_input_tokens,
                            output_tokens: total.output_tokens - prev.output_tokens,
                            reasoning_output_tokens: total.reasoning_output_tokens
                                - prev.reasoning_output_tokens,
                            total_tokens: total.total_tokens.saturating_sub(prev.total_tokens),
                        }
                    }
                    Some(_) => last_usage.unwrap_or(total),
                    None => total,
                };
                parser.last_codex_totals = Some(total);
                computed
            } else {
                last_usage?
            };

            let cache_read_tokens = delta.cached_input_tokens;
            let input_tokens = delta.input_tokens.saturating_sub(delta.cached_input_tokens);
            let (output_tokens, reasoning_tokens) = if delta.output_tokens
                >= delta.reasoning_output_tokens
                && (delta.total_tokens == 0
                    || delta.total_tokens <= delta.input_tokens.saturating_add(delta.output_tokens))
            {
                (
                    delta.output_tokens - delta.reasoning_output_tokens,
                    delta.reasoning_output_tokens,
                )
            } else {
                (delta.output_tokens, delta.reasoning_output_tokens)
            };

            let tokens = TokenCounts {
                input_tokens,
                cache_read_tokens,
                cache_write_tokens: 0,
                cache_write_5m_tokens: None,
                cache_write_1h_tokens: None,
                output_tokens,
                reasoning_tokens,
            };

            if tokens.is_zero() {
                return None;
            }

            let timestamp = value
                .get("timestamp")
                .and_then(parse_timestamp)
                .or_else(|| {
                    payload
                        .and_then(|p| p.get("timestamp"))
                        .and_then(parse_timestamp)
                })
                .or(fallback_mtime);

            let reported_cost_usd = payload
                .and_then(extract_cost_usd)
                .or_else(|| extract_cost_usd(info))
                .or_else(|| extract_cost_usd(value));

            Some(UsageEvent {
                provider: UsageProvider::Codex,
                model,
                session_id,
                dedup_key: None,
                timestamp,
                tokens,
                reported_cost_usd,
            })
        }
        _ => None,
    }
}

fn parse_claude_line(
    value: &Value,
    parser: &mut FileParserState,
    session_fallback: &str,
    fallback_mtime: Option<DateTime<Utc>>,
) -> Option<UsageEvent> {
    let line_session_id = get_session_id_field(value);
    if let Some(sid) = line_session_id {
        parser.session_id = Some(sid.to_owned());
    }

    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return None;
    }

    let message = value.get("message");
    let usage = message
        .and_then(|m| m.get("usage"))
        .or_else(|| value.get("usage"))?;
    let usage_map = usage.as_object()?;

    let model = message
        .and_then(|m| m.get("model"))
        .or_else(|| value.get("model"))
        .and_then(non_empty_str)
        .map(|m| {
            parser.last_model = Some(m.to_owned());
            m.to_owned()
        })
        .or_else(|| parser.last_model.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    let input_tokens = read_u64_field(usage_map, "input_tokens", "inputTokens").ok()?;
    let cache_read_tokens =
        read_u64_field(usage_map, "cache_read_input_tokens", "cacheReadInputTokens").ok()?;
    let mut cache_write_tokens = read_u64_field(
        usage_map,
        "cache_creation_input_tokens",
        "cacheCreationInputTokens",
    )
    .ok()?;
    let output_tokens = read_u64_field(usage_map, "output_tokens", "outputTokens").ok()?;

    let (cache_write_5m_tokens, cache_write_1h_tokens) = match usage_map
        .get("cache_creation")
        .or_else(|| usage_map.get("cacheCreation"))
    {
        None | Some(Value::Null) => (None, None),
        Some(Value::Object(cc)) => {
            let w5 =
                read_optional_u64_field(cc, "ephemeral_5m_input_tokens", "ephemeral5mInputTokens")
                    .ok()?;
            let w1h =
                read_optional_u64_field(cc, "ephemeral_1h_input_tokens", "ephemeral1hInputTokens")
                    .ok()?;
            (w5, w1h)
        }
        Some(_) => return None,
    };

    if cache_write_tokens == 0
        && (cache_write_5m_tokens.is_some() || cache_write_1h_tokens.is_some())
    {
        cache_write_tokens = cache_write_5m_tokens
            .unwrap_or(0)
            .saturating_add(cache_write_1h_tokens.unwrap_or(0));
    }

    let reasoning_tokens =
        match read_optional_u64_field(usage_map, "reasoning_tokens", "reasoningTokens").ok()? {
            Some(v) => v,
            None => read_u64_field(usage_map, "thinking_tokens", "thinkingTokens").ok()?,
        };

    let tokens = TokenCounts {
        input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cache_write_5m_tokens,
        cache_write_1h_tokens,
        output_tokens,
        reasoning_tokens,
    };

    if tokens.is_zero() {
        return None;
    }

    let message_id = message.and_then(|m| m.get("id")).and_then(non_empty_str);
    let request_id = value
        .get("requestId")
        .or_else(|| value.get("request_id"))
        .or_else(|| message.and_then(|m| m.get("requestId")))
        .or_else(|| message.and_then(|m| m.get("request_id")))
        .and_then(non_empty_str);

    let dedup_key = match (message_id, request_id) {
        (Some(mid), Some(rid)) => Some(format!("claude:{mid}:{rid}")),
        (Some(mid), None) => Some(format!("claude:{mid}")),
        (None, Some(rid)) => Some(format!("claude:req:{rid}")),
        (None, None) => None,
    };

    let timestamp = value
        .get("timestamp")
        .and_then(parse_timestamp)
        .or(fallback_mtime);

    let session_id = line_session_id
        .map(str::to_owned)
        .or_else(|| parser.session_id.clone())
        .unwrap_or_else(|| session_fallback.to_owned());

    let reported_cost_usd = extract_cost_usd(value);

    Some(UsageEvent {
        provider: UsageProvider::Claude,
        model,
        session_id,
        dedup_key,
        timestamp,
        tokens,
        reported_cost_usd,
    })
}

fn parse_optional_codex_totals(
    map: &Map<String, Value>,
    snake_key: &str,
    camel_key: &str,
) -> Result<Option<CodexCumulativeTotals>, ()> {
    match map.get(snake_key).or_else(|| map.get(camel_key)) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(obj)) => Ok(Some(CodexCumulativeTotals {
            input_tokens: read_u64_field(obj, "input_tokens", "inputTokens")?,
            cached_input_tokens: read_u64_field(obj, "cached_input_tokens", "cachedInputTokens")?,
            output_tokens: read_u64_field(obj, "output_tokens", "outputTokens")?,
            reasoning_output_tokens: read_u64_field(
                obj,
                "reasoning_output_tokens",
                "reasoningOutputTokens",
            )?,
            total_tokens: read_u64_field(obj, "total_tokens", "totalTokens")?,
        })),
        Some(_) => Err(()),
    }
}

fn read_u64_field(map: &Map<String, Value>, snake_key: &str, camel_key: &str) -> Result<u64, ()> {
    Ok(read_optional_u64_field(map, snake_key, camel_key)?.unwrap_or(0))
}

pub fn read_optional_u64_field(
    map: &Map<String, Value>,
    snake_key: &str,
    camel_key: &str,
) -> Result<Option<u64>, ()> {
    match map.get(snake_key).or_else(|| map.get(camel_key)) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => num.as_u64().map(Some).ok_or(()),
        Some(_) => Err(()),
    }
}

fn get_session_id_field(value: &Value) -> Option<&str> {
    value
        .get("sessionId")
        .or_else(|| value.get("session_id"))
        .and_then(non_empty_str)
}

pub fn non_empty_str(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub fn extract_cost_usd(value: &Value) -> Option<f64> {
    let keys = [
        "costUSD",
        "costUsd",
        "cost_usd",
        "reportedCostUsd",
        "reported_cost_usd",
        "total_cost_usd",
        "totalCostUsd",
    ];
    for key in keys {
        if let Some(cost) = value.get(key).and_then(Value::as_f64)
            && cost.is_finite()
            && cost >= 0.0
        {
            return Some(cost);
        }
    }
    None
}

pub fn parse_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    match value {
        Value::String(s) => DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.with_timezone(&Utc)),
        Value::Number(num) => {
            if let Some(raw) = num.as_i64() {
                if raw.unsigned_abs() >= EPOCH_MILLIS_THRESHOLD as u64 {
                    DateTime::from_timestamp_millis(raw)
                } else {
                    DateTime::from_timestamp(raw, 0)
                }
            } else if let Some(raw) = num.as_f64()
                && raw.is_finite()
            {
                if raw.abs() >= EPOCH_MILLIS_THRESHOLD as f64 {
                    DateTime::from_timestamp_millis(raw.trunc() as i64)
                } else {
                    let secs = raw.floor() as i64;
                    let nanos =
                        ((raw - secs as f64) * 1_000_000_000.0).clamp(0.0, 999_999_999.0) as u32;
                    DateTime::from_timestamp(secs, nanos)
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_codex_fork_or_subagent_meta(value: &Value, payload: Option<&Value>) -> bool {
    let has_fork_id = |obj: &Value| {
        obj.get("forked_from_id")
            .or_else(|| obj.get("forkedFromId"))
            .and_then(non_empty_str)
            .is_some()
    };
    if has_fork_id(value) || payload.is_some_and(has_fork_id) {
        return true;
    }

    let has_subagent_parent = |obj: &Value| {
        let Some(subagent) = obj.get("source").and_then(|s| s.get("subagent")) else {
            return false;
        };
        subagent
            .get("thread_spawn")
            .or_else(|| subagent.get("threadSpawn"))
            .and_then(|ts| {
                ts.get("parent_thread_id")
                    .or_else(|| ts.get("parentThreadId"))
            })
            .or_else(|| {
                subagent
                    .get("parent_thread_id")
                    .or_else(|| subagent.get("parentThreadId"))
            })
            .and_then(non_empty_str)
            .is_some()
    };

    has_subagent_parent(value) || payload.is_some_and(has_subagent_parent)
}

fn extract_codex_timestamp_ms(value: &Value, payload: Option<&Value>) -> Option<i64> {
    value
        .get("timestamp")
        .and_then(parse_timestamp)
        .or_else(|| {
            payload
                .and_then(|p| p.get("timestamp"))
                .and_then(parse_timestamp)
        })
        .map(|dt| dt.timestamp_millis())
}
