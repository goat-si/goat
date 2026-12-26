//! Reconciliation of moved or deleted log files and the bounded archive of their cursors.
//!
//! A cursor whose file disappeared is archived with its recorded events so usage totals survive
//! log rotation and deletion; past [`MAX_ARCHIVED_FILE_CURSORS`] the oldest archives fold into one
//! per-(provider, hour, model) rollup cursor. Moved out of `scanner.rs` unchanged except for the
//! [`ScanHooks`] calls that let a database-backed ledger keep events out of memory.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::path::Path;

use chrono::Timelike;

use super::cursor::{FileCursor, compute_head_hash};
use super::pricing::calculate_cost;
use super::pricing_catalog::{PricingCatalog, calculate_cost_with_catalog};
use super::scanner::{extract_file_identity, split_sqlite_identity, sqlite_wal_stamp};
use super::types::{TokenCounts, UsageEvent, UsageProvider};

pub(super) struct FileIdentityProbe {
    provider: UsageProvider,
    file_len: u64,
    inode: Option<u64>,
    dev: Option<u64>,
}

pub(super) fn probe_file_identity(
    path: &Path,
    provider: UsageProvider,
) -> Option<FileIdentityProbe> {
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

fn is_unverified_sqlite_cursor(cursor: &FileCursor) -> bool {
    cursor.head_len == 0
        && cursor
            .head_hash
            .as_deref()
            .is_some_and(|hash| hash.starts_with("sqlite-"))
}

fn head_hash_matches(cursor: &FileCursor, path: &Path, opened: &mut Option<File>) -> bool {
    if is_unverified_sqlite_cursor(cursor) {
        return false;
    }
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
    if let Some((expected_db_hash, expected_wal_stamp)) = split_sqlite_identity(expected_hash) {
        return compute_head_hash(file, cursor.head_len)
            .is_ok_and(|actual| actual == expected_db_hash)
            && sqlite_wal_stamp(path) == expected_wal_stamp;
    }
    compute_head_hash(file, cursor.head_len).is_ok_and(|actual| actual == expected_hash)
}

pub(super) fn find_matching_cursor(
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

pub(super) fn is_rollup_archive_cursor(cursor: &FileCursor) -> bool {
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

/// Fold one event into its `(provider, hour slot, model, priced)` rollup bucket.
fn fold_into_rollup(buckets: &mut BTreeMap<RollupKey, UsageEvent>, ev: UsageEvent) {
    let hour_slot = ev.timestamp.map(|ts| (ts.date_naive(), ts.hour()));
    let is_priced = ev.reported_cost_usd.is_some();
    let key = (ev.provider, hour_slot, ev.model.clone(), is_priced);
    match buckets.get_mut(&key) {
        Some(existing) => {
            add_token_counts(&mut existing.tokens, &ev.tokens);
            existing.reported_cost_usd = match (existing.reported_cost_usd, ev.reported_cost_usd) {
                (Some(a), Some(b)) => Some(a + b),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            };
        }
        None => {
            let slot_ts = hour_slot.and_then(|(d, h)| {
                d.and_hms_opt(h, 0, 0).map(|naive| {
                    chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(naive, chrono::Utc)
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
                    accepted: true,
                    credential_header_id: None,
                },
            );
        }
    }
}

/// Hard cap on rollup bucket count: collapse oldest dated buckets into undated per-(provider,
/// model, priced) all-time rows if cardinality ever exceeds MAX_ARCHIVED_ROLLUP_BUCKETS.
fn collapse_rollup_overflow(buckets: &mut BTreeMap<RollupKey, UsageEvent>) {
    if buckets.len() <= MAX_ARCHIVED_ROLLUP_BUCKETS {
        return;
    }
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

/// Storage callbacks of one scan, so a database-backed ledger loads and writes events only for
/// the cursors the scan changes ([`super::ledger_db`]). [`InMemoryHooks`] keeps every event resident.
pub(crate) trait ScanHooks {
    /// Make `cursor.events` hold the cursor's recorded events before the scanner changes them.
    fn load(&mut self, cursor: &mut FileCursor);
    /// The scanner is done with active file `key` for this pass.
    fn flush(&mut self, key: &str, cursor: &mut FileCursor);
    /// Feed `sink` the events of `evicted` archives in archive then event order, merged by dedup key
    /// alone, skipping every key still recorded by an `active` or `kept` cursor.
    fn evicted_events(
        &mut self,
        evicted: Vec<FileCursor>,
        active: &BTreeMap<String, FileCursor>,
        kept: &[FileCursor],
        sink: &mut dyn FnMut(UsageEvent),
    );
}

/// Hooks of a ledger whose events all live in memory (no database).
pub(crate) struct InMemoryHooks;

impl ScanHooks for InMemoryHooks {
    fn load(&mut self, _cursor: &mut FileCursor) {}

    fn flush(&mut self, _key: &str, _cursor: &mut FileCursor) {}

    fn evicted_events(
        &mut self,
        evicted: Vec<FileCursor>,
        active: &BTreeMap<String, FileCursor>,
        kept: &[FileCursor],
        sink: &mut dyn FnMut(UsageEvent),
    ) {
        let newly_evicted: Vec<UsageEvent> = evicted
            .into_iter()
            .flat_map(|cursor| cursor.events)
            .collect();
        if newly_evicted.is_empty() {
            return;
        }
        // Only the evicted keys matter: collect those still recorded elsewhere.
        let candidates: HashSet<&str> = newly_evicted
            .iter()
            .filter_map(|ev| ev.dedup_key.as_deref())
            .collect();
        let mut kept_dedup_keys: HashSet<String> = HashSet::new();
        for cursor in active.values().chain(kept.iter()) {
            for ev in &cursor.events {
                if let Some(key) = ev.dedup_key.as_deref()
                    && candidates.contains(key)
                {
                    kept_dedup_keys.insert(key.to_owned());
                }
            }
        }
        for ev in dedup_evicted(newly_evicted, |key| kept_dedup_keys.contains(key)) {
            sink(ev);
        }
    }
}

/// Merge evicted events sharing a dedup key (first occurrence keeps its place) and drop keys
/// for which `kept` is true, the rule compaction has always applied before folding.
pub(super) fn dedup_evicted(
    events: Vec<UsageEvent>,
    kept: impl Fn(&str) -> bool,
) -> Vec<UsageEvent> {
    let mut deduped: Vec<UsageEvent> = Vec::with_capacity(events.len());
    let mut key_idx: BTreeMap<String, usize> = BTreeMap::new();
    for ev in events {
        if let Some(key) = ev.dedup_key.as_deref() {
            if kept(key) {
                continue;
            }
            if let Some(&idx) = key_idx.get(key) {
                deduped[idx].merge_duplicate(&ev);
                continue;
            }
            key_idx.insert(key.to_owned(), deduped.len());
        }
        deduped.push(ev);
    }
    deduped
}

pub(super) fn compact_archived_files(
    archived: &mut Vec<FileCursor>,
    active_files: &BTreeMap<String, FileCursor>,
    pricing: Option<&PricingCatalog>,
    hooks: &mut dyn ScanHooks,
) {
    let mut existing_rollup: Vec<UsageEvent> = Vec::new();
    let mut individual: Vec<FileCursor> = Vec::with_capacity(archived.len());
    for mut entry in archived.drain(..) {
        if !entry.retains_history() {
            continue;
        }
        if is_rollup_archive_cursor(&entry) {
            hooks.load(&mut entry);
            existing_rollup.extend(entry.events);
        } else {
            individual.push(entry);
        }
    }

    let mut evicted: Vec<FileCursor> = Vec::new();
    if individual.len() > MAX_ARCHIVED_FILE_CURSORS {
        let evict_count = individual.len() - MAX_ARCHIVED_FILE_CURSORS;
        evicted.extend(individual.drain(..evict_count));
    }

    let mut buckets = BTreeMap::new();
    for ev in existing_rollup {
        fold_into_rollup(&mut buckets, ev);
    }
    if !evicted.is_empty() {
        // Evicted events are deduplicated against active files, kept individual archived cursors,
        // and each other BEFORE folding so resumed/forked transcripts are never double-counted.
        // Each one's per-request effective USD cost is frozen before folding tokens so summed
        // rollup buckets never cross per-request pricing tiers or mix reported/estimated.
        hooks.evicted_events(evicted, active_files, &individual, &mut |mut ev| {
            let cost = match pricing {
                Some(cat) => {
                    calculate_cost_with_catalog(cat, &ev.model, &ev.tokens, ev.reported_cost_usd)
                }
                None => calculate_cost(&ev.model, &ev.tokens, ev.reported_cost_usd),
            };
            ev.reported_cost_usd = cost.effective_usd;
            fold_into_rollup(&mut buckets, ev);
        });
    }

    if !buckets.is_empty() {
        collapse_rollup_overflow(&mut buckets);
        individual.push(FileCursor {
            events: buckets.into_values().collect(),
            ..FileCursor::default()
        });
    }

    *archived = individual;
}

pub(super) fn archive_cursor_preserving_totals(archived: &mut Vec<FileCursor>, cursor: FileCursor) {
    let duplicate_idx = archived.iter().position(|existing| {
        if is_rollup_archive_cursor(existing) || existing.provider != cursor.provider {
            return false;
        }
        // Only match by `(dev, inode)` when head digests do not disagree and never merge
        // unverified SQLite cursors that lack a content digest.
        let head_compatible = !is_unverified_sqlite_cursor(existing)
            && !is_unverified_sqlite_cursor(&cursor)
            && (existing.head_len == 0
                || cursor.head_len == 0
                || (existing.head_len == cursor.head_len
                    && existing.head_hash.is_some()
                    && existing.head_hash == cursor.head_hash));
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
