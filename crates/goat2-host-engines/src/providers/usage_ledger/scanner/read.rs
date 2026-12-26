//! Reads one discovered file incrementally: JSONL lines, whole JSON files and SQLite stores.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::providers::usage_ledger::archive::ScanHooks;
use crate::providers::usage_ledger::cursor::{
    CursorStore, FileCursor, FileParserState, HEAD_HASH_MAX_BYTES, compute_head_hash,
};
use crate::providers::usage_ledger::provider_scanners::{
    parse_antigravity_line, parse_cursor_line, parse_gemini_line, parse_grok_line_events,
    parse_muse_line, parse_pi_line,
};
use crate::providers::usage_ledger::types::{
    ScanStats, UsageEvent, UsageLedgerConfig, UsageProvider,
};

use super::parse::{parse_claude_line, parse_codex_line};
use super::{JsonFormat, LineRead, READER_BUFFER_CAPACITY, ScanCancelled, is_cancelled};

pub(super) struct ScanContext<'a> {
    pub(super) store: &'a mut CursorStore,
    pub(super) stats: &'a mut ScanStats,
    pub(super) hooks: &'a mut dyn ScanHooks,
    pub(super) cancel: &'a AtomicBool,
}

pub(super) fn scan_file(
    key: &str,
    path: &Path,
    provider: UsageProvider,
    config: &UsageLedgerConfig,
    ctx: &mut ScanContext<'_>,
) -> Result<(), ScanCancelled> {
    let ScanContext {
        store,
        stats,
        hooks,
        cancel,
    } = ctx;
    let cancel = *cancel;
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let metadata = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage log file; skipping");
            return Ok(());
        }
    };

    let file_len = metadata.len();
    let (modified_secs, modified_nanos, _) = extract_mtime(&metadata);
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
        return Ok(());
    }

    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            tracing::debug!(error = %err, "failed to open usage log file; skipping");
            return Ok(());
        }
    };
    let metadata = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat opened usage log file; skipping");
            return Ok(());
        }
    };
    let file_len = metadata.len();
    let (modified_secs, modified_nanos, fallback_mtime) = extract_mtime(&metadata);
    let (current_inode, current_dev) = extract_file_identity(&metadata);

    hooks.load(cursor);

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
        cursor.refused.clear();
        stats.files_reset_rotated += 1;
    }

    stats.files_scanned += 1;

    if file.seek(SeekFrom::Start(cursor.offset)).is_err() {
        return Ok(());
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
        UsageProvider::Codex
            | UsageProvider::Claude
            | UsageProvider::Gemini
            | UsageProvider::Antigravity
            | UsageProvider::Cursor
            | UsageProvider::Grok
            | UsageProvider::Pi
            | UsageProvider::Omo
            | UsageProvider::Other
    ) {
        Some(cursor.build_dedup_index())
    } else {
        None
    };

    while bytes_read_this_scan < config.max_bytes_per_file_per_scan {
        if is_cancelled(cancel) {
            return Err(ScanCancelled);
        }
        let read_outcome = match read_next_line_bounded(
            &mut reader,
            &mut line_buf,
            config.max_line_bytes,
            config.max_bytes_per_file_per_scan,
            bytes_read_this_scan,
            cancel,
        ) {
            Ok(outcome) => outcome,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted && is_cancelled(cancel) => {
                return Err(ScanCancelled);
            }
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

                // Most Codex and Claude lines (tool output, messages, reasoning) can neither add an
                // event nor change the parser state: one borrowed pass reads their `type` (and,
                // for Claude, the session id) without building a `Value` tree. Events and parser
                // state match the full parse. One counter differs: a skipped line that only the
                // full parse rejects (a number out of range, a lone surrogate escape) is no longer
                // counted in `malformed_lines_skipped`.
                match peek_line(provider, trimmed, &cursor.parser) {
                    LinePeek::Skip => continue,
                    LinePeek::Malformed => {
                        stats.malformed_lines_skipped += 1;
                        continue;
                    }
                    LinePeek::Parse => {}
                }

                #[cfg(test)]
                tests::note_full_parse();
                let value: Value = match serde_json::from_slice(trimmed) {
                    Ok(val) => val,
                    Err(_) => {
                        stats.malformed_lines_skipped += 1;
                        continue;
                    }
                };

                let parsed_events: Vec<UsageEvent> = match provider {
                    UsageProvider::Codex => parse_codex_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    )
                    .into_iter()
                    .collect(),
                    UsageProvider::Claude => parse_claude_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    )
                    .into_iter()
                    .collect(),
                    UsageProvider::Gemini => parse_gemini_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    )
                    .into_iter()
                    .collect(),
                    UsageProvider::Antigravity => parse_antigravity_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    )
                    .into_iter()
                    .collect(),
                    UsageProvider::Cursor => parse_cursor_line(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    )
                    .into_iter()
                    .collect(),
                    UsageProvider::Grok => parse_grok_line_events(
                        &value,
                        &mut cursor.parser,
                        &session_fallback,
                        fallback_mtime,
                    ),
                    UsageProvider::Pi | UsageProvider::Omo => {
                        parse_pi_line(&value, &mut cursor.parser, provider, &session_fallback)
                            .into_iter()
                            .collect()
                    }
                    UsageProvider::Other => {
                        parse_muse_line(&value, &session_fallback, fallback_mtime)
                            .into_iter()
                            .collect()
                    }
                    UsageProvider::OpenCode => Vec::new(),
                };

                for event in parsed_events {
                    if let Some(cutoff) = cursor.pruned_before_secs
                        && event.timestamp.is_some_and(|ts| ts.timestamp() < cutoff)
                    {
                        continue;
                    }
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
    Ok(())
}

pub(super) fn scan_whole_json_file<F>(
    key: &str,
    path: &Path,
    format: JsonFormat<F>,
    config: &UsageLedgerConfig,
    ctx: &mut ScanContext<'_>,
) -> Result<(), ScanCancelled>
where
    F: Fn(&Value, &str, Option<DateTime<Utc>>) -> Vec<UsageEvent>,
{
    let ScanContext {
        store,
        stats,
        hooks,
        cancel,
    } = ctx;
    let cancel = *cancel;
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let JsonFormat {
        provider,
        parse: parse_fn,
    } = format;
    let metadata = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage JSON file; skipping");
            return Ok(());
        }
    };

    let file_len = metadata.len();
    let (modified_secs, modified_nanos, _) = extract_mtime(&metadata);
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
        return Ok(());
    }

    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) => {
            tracing::debug!(error = %err, "failed to open usage JSON file; skipping");
            return Ok(());
        }
    };
    let metadata = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat opened usage JSON file; skipping");
            return Ok(());
        }
    };
    let file_len = metadata.len();
    let (modified_secs, modified_nanos, fallback_mtime) = extract_mtime(&metadata);
    let (current_inode, current_dev) = extract_file_identity(&metadata);

    hooks.load(cursor);

    if file_len > config.max_bytes_per_file_per_scan {
        stats.oversized_lines_skipped += 1;
        cursor.offset = file_len;
        cursor.file_len = file_len;
        cursor.inode = current_inode;
        cursor.dev = current_dev;
        cursor.modified_secs = modified_secs;
        cursor.modified_nanos = modified_nanos;
        return Ok(());
    }

    let mut bytes = Vec::with_capacity(usize::try_from(file_len).unwrap_or(0));
    if let Err(err) = file.read_to_end(&mut bytes) {
        tracing::debug!(error = %err, "failed to read usage JSON file; skipping");
        return Ok(());
    }
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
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
            cursor.refused.clear();
        }
    }

    cursor.offset = file_len;
    cursor.file_len = file_len;
    cursor.inode = current_inode;
    cursor.dev = current_dev;
    cursor.modified_secs = modified_secs;
    cursor.modified_nanos = modified_nanos;
    Ok(())
}

pub(super) fn scan_sqlite_file<F>(
    key: &str,
    path: &Path,
    provider: UsageProvider,
    ctx: &mut ScanContext<'_>,
    scan_fn: F,
) -> Result<(), ScanCancelled>
where
    F: Fn(&Path, Option<DateTime<Utc>>, &AtomicBool) -> Result<Vec<UsageEvent>, String>,
{
    let ScanContext {
        store,
        stats,
        hooks,
        cancel,
    } = ctx;
    let cancel = *cancel;
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    let metadata = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            tracing::debug!(error = %err, "failed to stat usage sqlite db; skipping");
            return Ok(());
        }
    };

    let file_len = metadata.len();
    let (modified_secs, modified_nanos, fallback_mtime) = extract_mtime(&metadata);
    let (current_inode, current_dev) = extract_file_identity(&metadata);

    let existed = store.files.contains_key(key);
    let cursor = store.files.entry(key.to_owned()).or_default();
    cursor.provider = Some(provider);

    let prev_wal_hint = existed
        .then(|| sqlite_wal_stamp_from_head_hash(cursor.head_hash.as_deref()))
        .flatten();
    let wal_stamp = sqlite_wal_stamp_with_hint(path, prev_wal_hint);

    if existed
        && file_len == cursor.file_len
        && cursor.modified_secs.is_some()
        && cursor.modified_secs == modified_secs
        && cursor.modified_nanos == modified_nanos
        && cursor.inode == current_inode
        && cursor.dev == current_dev
        && prev_wal_hint == Some(wal_stamp.as_str())
        && (file_len == 0 || cursor.head_len > 0)
    {
        stats.files_skipped_unchanged += 1;
        return Ok(());
    }
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }
    hooks.load(cursor);

    let parsed = match scan_fn(path, fallback_mtime, cancel) {
        Ok(events) => events,
        Err(_) if is_cancelled(cancel) => return Err(ScanCancelled),
        Err(err) => {
            tracing::debug!(error = %err, "skipping unreadable/invalid usage sqlite db");
            return Ok(());
        }
    };
    if is_cancelled(cancel) {
        return Err(ScanCancelled);
    }

    stats.files_scanned += 1;
    stats.bytes_read = stats.bytes_read.saturating_add(file_len);
    let added = replace_cursor_events_deduped(cursor, parsed);
    stats.events_added = stats.events_added.saturating_add(added);

    let (head_len, head_hash) =
        compute_sqlite_identity_hash(path, file_len, &wal_stamp).unwrap_or((0, wal_stamp));

    cursor.offset = file_len;
    cursor.file_len = file_len;
    cursor.head_len = head_len;
    cursor.head_hash = Some(head_hash);
    cursor.inode = current_inode;
    cursor.dev = current_dev;
    cursor.modified_secs = modified_secs;
    cursor.modified_nanos = modified_nanos;
    Ok(())
}

/// Prefix bytes hashed for SQLite DB identity (64 KiB covers header, schema, and initial data
/// pages so two distinct DBs sharing identical DDL never share the same identity digest).
const SQLITE_HEAD_HASH_MAX_BYTES: u64 = 64 * 1024;
const SQLITE_IDENTITY_PREFIX: &str = "sqlite-id:";

pub(crate) fn split_sqlite_identity(head_hash: &str) -> Option<(&str, &str)> {
    head_hash
        .strip_prefix(SQLITE_IDENTITY_PREFIX)?
        .split_once('|')
}

fn sqlite_wal_stamp_from_head_hash(head_hash: Option<&str>) -> Option<&str> {
    let raw = head_hash?;
    if let Some((_, wal)) = split_sqlite_identity(raw) {
        Some(wal)
    } else if raw.starts_with("sqlite-wal:") {
        Some(raw)
    } else {
        None
    }
}

fn compute_sqlite_identity_hash(
    db_path: &Path,
    fallback_len: u64,
    wal_stamp: &str,
) -> Option<(u64, String)> {
    let mut file = File::open(db_path).ok()?;
    let actual_len = file.metadata().map(|m| m.len()).unwrap_or(fallback_len);
    let head_len = actual_len.min(SQLITE_HEAD_HASH_MAX_BYTES);
    if head_len == 0 {
        return None;
    }
    let db_hash = compute_head_hash(&mut file, head_len).ok()?;
    Some((
        head_len,
        format!("{SQLITE_IDENTITY_PREFIX}{db_hash}|{wal_stamp}"),
    ))
}

pub(crate) fn sqlite_wal_stamp(db_path: &Path) -> String {
    sqlite_wal_stamp_with_hint(db_path, None)
}

fn sqlite_wal_stamp_with_hint(db_path: &Path, prev_hint: Option<&str>) -> String {
    let mut wal_os = db_path.as_os_str().to_os_string();
    wal_os.push("-wal");
    let wal_path = PathBuf::from(wal_os);
    match std::fs::metadata(&wal_path) {
        Ok(meta) => {
            let wal_len = meta.len();
            let (secs, nanos, wal_dt) = extract_mtime(&meta);
            let prefix = format!("sqlite-wal:{wal_len}:{secs:?}:{nanos:?}:");
            // Fast path: when a historical WAL file's size and nanosecond mtime are unchanged and
            // it was not touched in the last 5 seconds, reuse the stored stamp without opening/hashing it.
            if let Some(prev) = prev_hint
                && prev.starts_with(&prefix)
                && wal_dt.is_some_and(|dt| (Utc::now() - dt).num_seconds() >= 5)
            {
                return prev.to_owned();
            }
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
            format!("{prefix}{hex}")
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
        if let Some(cutoff) = cursor.pruned_before_secs
            && ev.timestamp.is_some_and(|ts| ts.timestamp() < cutoff)
        {
            continue;
        }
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
    cursor.refused = fresh.refused;
    new_keyed.saturating_add(new_unkeyed.saturating_sub(prev_unkeyed))
}

fn read_next_line_bounded<R: BufRead>(
    reader: &mut R,
    line_buf: &mut Vec<u8>,
    max_line_bytes: usize,
    max_bytes_per_scan: u64,
    bytes_read_this_scan: u64,
    cancel: &AtomicBool,
) -> std::io::Result<LineRead> {
    line_buf.clear();
    let enforce_budget = bytes_read_this_scan > 0;
    let budget_left = max_bytes_per_scan.saturating_sub(bytes_read_this_scan);
    let max_line_u64 = max_line_bytes as u64;

    let mut total_line_bytes: u64 = 0;
    let mut oversized = false;

    loop {
        if is_cancelled(cancel) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "usage ledger scan cancelled",
            ));
        }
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
pub(in crate::providers::usage_ledger) fn extract_file_identity(
    metadata: &std::fs::Metadata,
) -> (Option<u64>, Option<u64>) {
    use std::os::unix::fs::MetadataExt;
    (Some(metadata.ino()), Some(metadata.dev()))
}

#[cfg(not(unix))]
pub(in crate::providers::usage_ledger) fn extract_file_identity(
    _metadata: &std::fs::Metadata,
) -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// What the borrowed first pass decided about one JSONL line.
enum LinePeek {
    /// Valid JSON that can neither add an event nor change the parser state.
    Skip,
    /// Not UTF-8, which the full parse rejects too (counted in `malformed_lines_skipped`).
    Malformed,
    /// Needs the full `Value` parse and the provider parser.
    Parse,
}

/// A Codex rollout line as far as [`super::parse::parse_codex_line`] looks before acting: the
/// top-level `type` and, for `event_msg`, the payload's `type`. Every other field is skipped
/// by serde without being materialized.
#[derive(Deserialize)]
struct CodexLinePeek<'a> {
    #[serde(rename = "type", borrow, default)]
    record_type: Cow<'a, str>,
    #[serde(borrow, default)]
    payload: Option<CodexPayloadPeek<'a>>,
}

#[derive(Deserialize)]
struct CodexPayloadPeek<'a> {
    #[serde(rename = "type", borrow, default)]
    payload_type: Cow<'a, str>,
}

impl CodexLinePeek<'_> {
    /// The record types `parse_codex_line` acts on; any other line returns `None` there without
    /// touching the parser state.
    fn is_relevant(&self) -> bool {
        match self.record_type.as_ref() {
            "session_meta" | "turn_context" | "token_usage_record" | "token_count" => true,
            "event_msg" => self
                .payload
                .as_ref()
                .is_some_and(|payload| payload.payload_type == "token_count"),
            _ => false,
        }
    }
}

/// A Claude transcript line as far as [`super::parse::parse_claude_line`] looks before acting:
/// its `type` and the session id every line may carry.
#[derive(Deserialize)]
struct ClaudeLinePeek<'a> {
    #[serde(rename = "type", borrow, default)]
    record_type: Cow<'a, str>,
    #[serde(rename = "sessionId", default)]
    session_id_camel: SessionIdField,
    #[serde(rename = "session_id", default)]
    session_id_snake: SessionIdField,
}

/// A session id key: absent, a string, or any other JSON value (which, like `null`, still hides
/// the snake-case key, matching `get_session_id_field`).
#[derive(Default)]
enum SessionIdField {
    #[default]
    Absent,
    Text(String),
    Other,
}

impl<'de> Deserialize<'de> for SessionIdField {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::String(text) => Self::Text(text),
            _ => Self::Other,
        })
    }
}

impl ClaudeLinePeek<'_> {
    /// Same answer as `get_session_id_field` on the parsed line.
    fn session_id(&self) -> Option<String> {
        let field = match &self.session_id_camel {
            SessionIdField::Absent => &self.session_id_snake,
            present => present,
        };
        match field {
            SessionIdField::Text(text) => {
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            SessionIdField::Absent | SessionIdField::Other => None,
        }
    }
}

/// One borrowed pass over `line`, deciding whether it needs the full parse. It never changes the
/// parser state itself: a Claude line whose session id differs from the parser's takes the full
/// parse, so the parser applies it exactly as before (and only for a line the full parse accepts).
/// Only JSON objects are peeked (serde would also read a positional array into the peek struct);
/// other lines and other providers always take the full parse.
fn peek_line(provider: UsageProvider, line: &[u8], parser: &FileParserState) -> LinePeek {
    if !matches!(provider, UsageProvider::Codex | UsageProvider::Claude)
        || line.first() != Some(&b'{')
    {
        return LinePeek::Parse;
    }
    // The full parse rejects invalid UTF-8 anywhere; a skipped field is not checked by serde.
    let Ok(line) = std::str::from_utf8(line) else {
        return LinePeek::Malformed;
    };
    match provider {
        UsageProvider::Codex => match serde_json::from_str::<CodexLinePeek<'_>>(line) {
            Ok(peek) if peek.is_relevant() => LinePeek::Parse,
            Ok(_) => LinePeek::Skip,
            // Any shape the peek does not expect (a non-string `type`, a duplicate key, a
            // non-object `payload`, invalid JSON) takes the full parse, which decides.
            Err(_) => LinePeek::Parse,
        },
        UsageProvider::Claude => match serde_json::from_str::<ClaudeLinePeek<'_>>(line) {
            Ok(peek) if peek.record_type == "assistant" => LinePeek::Parse,
            Ok(peek) => match peek.session_id() {
                Some(session_id) if parser.session_id.as_deref() != Some(session_id.as_str()) => {
                    LinePeek::Parse
                }
                _ => LinePeek::Skip,
            },
            // Any shape the peek does not expect (a non-string `type`, a duplicate key, a
            // non-object `payload`, invalid JSON) takes the full parse, which decides.
            Err(_) => LinePeek::Parse,
        },
        _ => LinePeek::Parse,
    }
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
