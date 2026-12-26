//! Incremental JSONL, JSON, and SQLite scanner for the Usage Ledger.
//!
//! Discovers session logs under the configured Codex, Claude, Gemini CLI, Antigravity,
//! OpenCode, and Cursor roots, tracks byte offsets / file identities in [`CursorStore`],
//! handles truncation/rotation and partial trailing lines cleanly, and normalizes events
//! into non-overlapping [`TokenCounts`](super::types::TokenCounts).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::antigravity_proto::scan_antigravity_sqlite_db_with_cancel;
use super::archive::{
    InMemoryHooks, ScanHooks, archive_cursor_preserving_totals, compact_archived_files,
    find_matching_cursor, probe_file_identity,
};
use super::cursor::{CursorStore, FileCursor};
use super::pricing_catalog::PricingCatalog;
use super::provider_scanners::{
    parse_gemini_chat_json, parse_opencode_message_file, scan_cursor_sqlite_db_with_cancel,
    scan_opencode_sqlite_db_with_cancel,
};
use super::types::{ScanStats, UsageLedgerConfig, UsageProvider};

/// Returned when a cooperative cancellation flag interrupted an in-progress usage-ledger scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScanCancelled;

/// Shared never-cancelled sentinel for callers that do not pass a cancellation flag.
pub(crate) static NEVER_CANCELLED: AtomicBool = AtomicBool::new(false);

#[inline]
pub(crate) fn is_cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Acquire)
}

mod discover;
mod parse;
mod read;

pub(crate) use discover::DirScanCache;
use discover::{
    discover_antigravity_files, discover_cursor_files, discover_gemini_files, discover_grok_files,
    discover_jsonl_files, discover_muse_files, discover_opencode_files,
};
pub use parse::{extract_cost_usd, non_empty_str, parse_timestamp, read_optional_u64_field};
use read::{ScanContext, scan_file, scan_sqlite_file, scan_whole_json_file};
pub(super) use read::{extract_file_identity, split_sqlite_identity, sqlite_wal_stamp};

const READER_BUFFER_CAPACITY: usize = 64 * 1024;
const EPOCH_MILLIS_THRESHOLD: i64 = 1_000_000_000_000;
/// Maximum timestamp gap (in milliseconds) for copied ancestor `token_count` lines at
/// the start of a forked or subagent Codex rollout.
const CODEX_FORK_BURST_WINDOW_MS: i64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileFormat {
    Jsonl,
    MuseJsonl,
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

/// How a whole-file JSON log is read: its provider and parser.
struct JsonFormat<F> {
    provider: UsageProvider,
    parse: F,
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
    scan_all_with_hooks(config, store, pricing, &mut InMemoryHooks)
}

/// [`scan_all_with_pricing`] with storage callbacks: `hooks.load` runs before any cursor's events
/// change, `hooks.flush` after each discovered file is scanned (see [`ScanHooks`]).
pub(crate) fn scan_all_with_hooks(
    config: &UsageLedgerConfig,
    store: &mut CursorStore,
    pricing: Option<&PricingCatalog>,
    hooks: &mut dyn ScanHooks,
) -> (ScanStats, bool) {
    scan_all_with_hooks_and_dir_cache(config, store, pricing, hooks, None)
}

/// [`scan_all_with_hooks`] with an optional directory mtime cache for skipping unchanged
/// historical `YYYY/MM/DD` directories during incremental scans.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn scan_all_with_hooks_and_dir_cache(
    config: &UsageLedgerConfig,
    store: &mut CursorStore,
    pricing: Option<&PricingCatalog>,
    hooks: &mut dyn ScanHooks,
    dir_cache: Option<&mut DirScanCache<'_>>,
) -> (ScanStats, bool) {
    scan_all_with_hooks_dir_cache_and_cancel(
        config,
        store,
        pricing,
        hooks,
        dir_cache,
        &NEVER_CANCELLED,
    )
    .unwrap_or_default()
}

/// [`scan_all_with_hooks_and_dir_cache`] with cooperative cancellation checked across discovery,
/// stat/reconciliation loops, per-file/per-line reads, and SQLite provider scans.
pub(crate) fn scan_all_with_hooks_dir_cache_and_cancel(
    config: &UsageLedgerConfig,
    store: &mut CursorStore,
    pricing: Option<&PricingCatalog>,
    hooks: &mut dyn ScanHooks,
    mut dir_cache: Option<&mut DirScanCache<'_>>,
    cancel: &AtomicBool,
) -> Result<(ScanStats, bool), ScanCancelled> {
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let mut stats = ScanStats::default();
    let mut store_dirty = false;
    let mut discovered = Vec::new();
    let mut seen_keys = HashSet::new();

    let mut codex_ok = true;
    for codex_dir in config.effective_codex_dirs() {
        codex_ok &= discover_jsonl_files(
            &codex_dir,
            UsageProvider::Codex,
            config.max_dir_depth,
            &mut seen_keys,
            &mut discovered,
            dir_cache.as_deref_mut(),
            cancel,
        );
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
    }
    let mut claude_ok = true;
    for claude_dir in config.effective_claude_dirs() {
        claude_ok &= discover_jsonl_files(
            &claude_dir,
            UsageProvider::Claude,
            config.max_dir_depth,
            &mut seen_keys,
            &mut discovered,
            dir_cache.as_deref_mut(),
            cancel,
        );
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
    }
    let antigravity_ok =
        discover_antigravity_files(config, &mut seen_keys, &mut discovered, cancel);
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let gemini_ok = discover_gemini_files(config, &mut seen_keys, &mut discovered, cancel);
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let opencode_ok = discover_opencode_files(config, &mut seen_keys, &mut discovered, cancel);
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let cursor_ok = discover_cursor_files(config, &mut seen_keys, &mut discovered, cancel);
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let grok_ok = discover_grok_files(
        config,
        &mut seen_keys,
        &mut discovered,
        dir_cache.as_deref_mut(),
        cancel,
    );
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let pi_ok = discover_jsonl_files(
        &config.effective_pi_dir(),
        UsageProvider::Pi,
        config.max_dir_depth,
        &mut seen_keys,
        &mut discovered,
        dir_cache.as_deref_mut(),
        cancel,
    );
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let mut omo_ok = true;
    for dir in config.effective_omo_dirs() {
        omo_ok &= discover_jsonl_files(
            &dir,
            UsageProvider::Omo,
            config.max_dir_depth,
            &mut seen_keys,
            &mut discovered,
            dir_cache.as_deref_mut(),
            cancel,
        );
    }
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let muse_ok = discover_muse_files(
        config,
        &mut seen_keys,
        &mut discovered,
        dir_cache.as_deref_mut(),
        cancel,
    );
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }

    discovered.sort_by(|a, b| a.key.cmp(&b.key));
    stats.files_discovered = discovered.len();

    let skipped_prefixes: &[PathBuf] = dir_cache
        .as_deref()
        .map_or(&[], |cache| cache.skipped_prefixes.as_slice());

    // Separate missing cursors whose provider root was cleanly scanned (or absent).
    // A transient permission or mount error keeps existing active cursors intact.
    // For cursors inside historical directories whose directory enumeration was skipped via
    // `dir_cache`, stat the known file directly (zero `read_dir`/`open`): unchanged files skip
    // immediately, while in-place appends to resumed old sessions are still queued for scanning.
    let mut missing_keys = Vec::new();
    let mut revived_from_skipped: Vec<DiscoveredFile> = Vec::new();
    for (key, cursor) in &store.files {
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
        if seen_keys.contains(key) {
            continue;
        }
        if !skipped_prefixes.is_empty()
            && skipped_prefixes
                .iter()
                .any(|prefix| Path::new(key).starts_with(prefix))
        {
            match std::fs::symlink_metadata(key) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    // Never follow a symlink that replaced a previously regular historical file:
                    // fall through to prune/archive so the ledger cannot read outside the root.
                }
                Ok(meta) if meta.is_file() => {
                    let (mod_secs, mod_nanos) = meta
                        .modified()
                        .ok()
                        .map(|t| {
                            let dt: chrono::DateTime<chrono::Utc> = t.into();
                            (Some(dt.timestamp()), Some(dt.timestamp_subsec_nanos()))
                        })
                        .unwrap_or((None, None));
                    let (ino, dev) = extract_file_identity(&meta);
                    let unchanged = meta.len() == cursor.offset
                        && cursor.modified_secs.is_some()
                        && cursor.modified_secs == mod_secs
                        && cursor.modified_nanos == mod_nanos
                        && cursor.inode == ino
                        && cursor.dev == dev;
                    if unchanged {
                        stats.files_discovered += 1;
                        stats.files_skipped_unchanged += 1;
                    } else if let Some(provider) = cursor.provider {
                        let format = if provider == UsageProvider::Other {
                            FileFormat::MuseJsonl
                        } else {
                            FileFormat::Jsonl
                        };
                        revived_from_skipped.push(DiscoveredFile {
                            key: key.clone(),
                            path: PathBuf::from(key),
                            provider,
                            format,
                        });
                    }
                    continue;
                }
                Ok(_) => {
                    // Replaced by a directory or special file: fall through to prune/archive.
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    // File was deleted inside the skipped dir: fall through to prune/archive.
                }
                Err(_) => {
                    stats.files_discovered += 1;
                    stats.files_skipped_unchanged += 1;
                    continue;
                }
            }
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
            Some(UsageProvider::Other) => muse_ok,
            _ => true,
        };
        if root_ok {
            missing_keys.push(key.clone());
        }
    }
    if !revived_from_skipped.is_empty() {
        stats.files_discovered += revived_from_skipped.len();
        discovered.extend(revived_from_skipped);
        discovered.sort_by(|a, b| a.key.cmp(&b.key));
    }

    let mut missing_cursor_keys: Vec<String> = Vec::with_capacity(missing_keys.len());
    let mut missing_cursors: Vec<FileCursor> = Vec::with_capacity(missing_keys.len());
    for key in missing_keys {
        if let Some(cursor) = store.files.remove(&key) {
            missing_cursor_keys.push(key);
            missing_cursors.push(cursor);
        }
    }

    // Reconcile newly discovered paths against missing cursors (renamed files) and
    // previously archived cursors (files that reappeared) by `(dev, inode)` or `(head_len, head_hash)`
    // so rotated/renamed/re-scanned files are migrated without double-counting.
    for item in &discovered {
        if is_cancelled(cancel) {
            for (key, cursor) in missing_cursor_keys.into_iter().zip(missing_cursors) {
                store.files.insert(key, cursor);
            }
            return Err(ScanCancelled);
        }
        if store.files.contains_key(&item.key) {
            continue;
        }
        let Some(probe) = probe_file_identity(&item.path, item.provider) else {
            continue;
        };

        if let Some(idx) = find_matching_cursor(&missing_cursors, &probe, &item.path) {
            missing_cursor_keys.swap_remove(idx);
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

    if is_cancelled(cancel) {
        for (key, cursor) in missing_cursor_keys.into_iter().zip(missing_cursors) {
            store.files.insert(key, cursor);
        }
        return Err(ScanCancelled);
    }

    // Any remaining missing cursors truly disappeared or rotated outside discovered roots.
    // Prune them from the active `files` map, but preserve their recorded events in
    // `store.archived_files` so historical usage totals survive log rotation and deletion.
    let mut archived_changed = false;
    for cursor in missing_cursors {
        stats.files_pruned += 1;
        store_dirty = true;
        if cursor.retains_history() {
            archive_cursor_preserving_totals(&mut store.archived_files, cursor);
            archived_changed = true;
        }
    }
    if archived_changed {
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
        compact_archived_files(&mut store.archived_files, &store.files, pricing, hooks);
    }

    for item in &discovered {
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
        #[cfg(any(test, feature = "test-support"))]
        scan_hook::run(&item.path);
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
        let mut ctx = ScanContext {
            store,
            stats: &mut stats,
            hooks,
            cancel,
        };
        match item.format {
            FileFormat::Jsonl | FileFormat::MuseJsonl => {
                scan_file(&item.key, &item.path, item.provider, config, &mut ctx)?
            }
            FileFormat::GeminiJson => scan_whole_json_file(
                &item.key,
                &item.path,
                JsonFormat {
                    provider: UsageProvider::Gemini,
                    parse: parse_gemini_chat_json,
                },
                config,
                &mut ctx,
            )?,
            FileFormat::OpenCodeJson => scan_whole_json_file(
                &item.key,
                &item.path,
                JsonFormat {
                    provider: UsageProvider::OpenCode,
                    parse: parse_opencode_message_file,
                },
                config,
                &mut ctx,
            )?,
            FileFormat::OpenCodeSqlite => scan_sqlite_file(
                &item.key,
                &item.path,
                UsageProvider::OpenCode,
                &mut ctx,
                scan_opencode_sqlite_db_with_cancel,
            )?,
            FileFormat::AntigravitySqlite => scan_sqlite_file(
                &item.key,
                &item.path,
                UsageProvider::Antigravity,
                &mut ctx,
                scan_antigravity_sqlite_db_with_cancel,
            )?,
            FileFormat::CursorSqlite => scan_sqlite_file(
                &item.key,
                &item.path,
                UsageProvider::Cursor,
                &mut ctx,
                scan_cursor_sqlite_db_with_cancel,
            )?,
        }
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
        if let Some(cursor) = store.files.get_mut(&item.key) {
            hooks.flush(&item.key, cursor);
        }
    }

    Ok((stats, store_dirty))
}

/// Test hook invoked per discovered file during scanning so regression tests can deterministically
/// synchronize with an in-progress scan without sleeps or wall-clock assertions.
#[cfg(any(test, feature = "test-support"))]
pub mod scan_hook {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    type Hook = Arc<dyn Fn(&Path) + Send + Sync>;
    struct Entry {
        id: u64,
        prefix: PathBuf,
        hook: Hook,
    }

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    static HOOKS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

    pub struct Guard(u64);

    impl Drop for Guard {
        fn drop(&mut self) {
            HOOKS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|entry| entry.id != self.0);
        }
    }

    pub fn install(prefix: &Path, hook: impl Fn(&Path) + Send + Sync + 'static) -> Guard {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let prefix = std::fs::canonicalize(prefix).unwrap_or_else(|_| prefix.to_path_buf());
        HOOKS.lock().unwrap_or_else(|e| e.into_inner()).push(Entry {
            id,
            prefix,
            hook: Arc::new(hook),
        });
        Guard(id)
    }

    pub(super) fn run(path: &Path) {
        let matched: Vec<Hook> = HOOKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|entry| path.starts_with(&entry.prefix))
            .map(|entry| entry.hook.clone())
            .collect();
        for hook in matched {
            hook(path);
        }
    }
}
