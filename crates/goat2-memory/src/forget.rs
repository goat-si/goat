//! Full multi-layer memory forget, salted-shingle tombstone persistence (`forgotten.jsonl`),
//! `.history/` + `runs.jsonl` + episodic `.md`/`.jsonl` scrubbing, and anti-resurrection.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use goat2_contracts::{MemoryForgetTarget, MemoryHlc};
use serde::{Deserialize, Serialize};
use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::MemoryError;
use crate::episodic::{EpisodicRecord, parse_shard_records, render_markdown_shard};
use crate::history::{scrub_all_history_records, scrub_runs_ledger};
use crate::io::{atomic_remove, atomic_write, page_id_for_doc, safe_read_to_string, sha256_hex};
use crate::paths::{
    FORGOTTEN_PATH, L1_FILES, conflict_target_slug, path_to_slug, resolve_no_symlinks,
};

/// One durable tombstone line stored in `forgotten.jsonl`.
///
/// For sentence forgets, `forgotten.jsonl` stores ONLY salted shingle hashes
/// (`salt` + `shingle_hashes`) and a non-sensitive `redacted_label` (`sentence` is cleared to
/// `None`) so forgotten plaintext is never persisted in `forgotten.jsonl`.
/// Legacy v1 tombstones carrying plaintext `sentence` remain readable and are automatically
/// migrated to salted shingle hashes on store open.
///
/// Note: cross-device `MemoryOpKind::Forget` sync ops currently use the frozen v1
/// `MemoryForgetTarget` contract in `goat2-contracts/src/memory_sync.rs` (outside Lane M1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgetTombstone {
    pub tombstone_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Stable frontmatter ULID `id` of the forgotten page when known (survives renames).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// Per-tombstone random salt paired with `shingle_hashes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salt: Option<String>,
    /// Salted SHA-256 shingle hashes of the forgotten sentence/phrase (zero plaintext on disk).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shingle_hashes: Vec<String>,
    /// Redacted human-safe audit label (e.g. `"[redacted 34 chars]"`), never containing plaintext.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_label: Option<String>,
    /// For a path-only forget, the SHA-256 of the purged file content so anti-resurrection blocks
    /// only re-inserting that forgotten content rather than permanently bricking future writes to
    /// the path (e.g. `MEMORY.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    /// Causal HLC stamp of the forget op (used to reject pre-forget stale remote Puts even
    /// after a newer post-forget write replaces the path's LWW record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hlc: Option<MemoryHlc>,
    /// Origin device ID of the forget op, paired with `hlc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Devices that have ACKed purging this tombstone locally (for `N/M devices` UI reporting).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub purged_devices: BTreeSet<String>,
    pub at: String,
    pub actor: String,
}

impl ForgetTombstone {
    /// Builds a `MemoryForgetTarget` wire payload for syncing to peers.
    pub fn to_target(&self) -> MemoryForgetTarget {
        MemoryForgetTarget {
            tombstone_id: self.tombstone_id.clone(),
            memory_id: self.memory_id.clone(),
            sentence: self.sentence.clone(),
            source_id: self.source_id.clone(),
            path: self.path.clone(),
        }
    }

    /// Reconstructs a `ForgetTombstone` from a remote `MemoryForgetTarget` and immediately computes
    /// salted shingle hashes + redacted label when `target.sentence` is present.
    pub fn from_target(target: &MemoryForgetTarget, at: String, actor: String) -> Self {
        let mut ts = Self {
            tombstone_id: target.tombstone_id.clone(),
            memory_id: target.memory_id.clone(),
            sentence: target.sentence.clone(),
            source_id: target.source_id.clone(),
            path: target.path.clone(),
            page_id: None,
            salt: None,
            shingle_hashes: Vec::new(),
            redacted_label: None,
            content_sha256: None,
            hlc: None,
            origin: None,
            purged_devices: BTreeSet::new(),
            at,
            actor,
        };
        ts.populate_salted_shingles_from_sentence();
        ts
    }

    /// Populates `salt`, `shingle_hashes`, and `redacted_label` from `self.sentence` if not already set.
    pub fn populate_salted_shingles_from_sentence(&mut self) {
        let Some(ref raw) = self.sentence else {
            return;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.salt.is_none() || self.shingle_hashes.is_empty() {
            let salt = self
                .salt
                .clone()
                .unwrap_or_else(|| format!("s-{}", Uuid::new_v4().simple()));
            let hashes = compute_salted_shingles(&salt, trimmed);
            if !hashes.is_empty() {
                self.salt = Some(salt);
                self.shingle_hashes = hashes;
            }
        }
        if self.redacted_label.is_none() {
            let char_len = trimmed.chars().count();
            self.redacted_label = Some(format!("[redacted {char_len} chars]"));
        }
    }

    /// Returns a disk-safe clone for `forgotten.jsonl` with plaintext `sentence` stripped whenever
    /// salted shingle hashes are populated.
    pub fn redacted_for_disk(&self) -> Self {
        let mut clone = self.clone();
        clone.populate_salted_shingles_from_sentence();
        if !clone.shingle_hashes.is_empty() {
            clone.sentence = None;
        }
        clone
    }

    pub fn has_selector(&self) -> bool {
        self.memory_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || self
                .sentence
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || !self.shingle_hashes.is_empty()
            || self
                .source_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || self.path.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .page_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    /// True if this tombstone targets an entire path (with no narrower selector).
    pub fn is_whole_path_tombstone(&self) -> bool {
        self.path.is_some()
            && self.memory_id.is_none()
            && self.sentence.is_none()
            && self.shingle_hashes.is_empty()
            && self.source_id.is_none()
    }

    /// Checks whether a text matches this tombstone's salted shingle hashes OR legacy plaintext sentence.
    pub fn matches_text_selector(&self, text: &str) -> bool {
        if let Some(ref salt) = self.salt
            && !self.shingle_hashes.is_empty()
            && matches_salted_shingles(salt, &self.shingle_hashes, text)
        {
            return true;
        }
        if let Some(ref sent) = self.sentence {
            let needle = normalize_ws(sent);
            if !needle.is_empty() && normalize_ws(text).contains(&needle) {
                return true;
            }
        }
        false
    }

    /// Checks whether a candidate text/metadata tuple is forbidden by this tombstone.
    pub fn matches_item(
        &self,
        path: Option<&str>,
        memory_id: Option<&str>,
        source_id: Option<&str>,
        text: &str,
    ) -> bool {
        if let Some(tp) = &self.path {
            if self.is_whole_path_tombstone() {
                let path_matches = path == Some(tp.as_str())
                    || self
                        .page_id
                        .as_deref()
                        .is_some_and(|pid| crate::io::parse_frontmatter(text).id() == Some(pid));
                if !path_matches {
                    return false;
                }
                // Suppress re-inserting the exact forgotten content, never permanently bricking
                // unrelated future writes to the same path (e.g. `MEMORY.md`).
                if let Some(ref hash) = self.content_sha256 {
                    return sha256_hex(text.as_bytes()) == *hash;
                }
                return false;
            }
            if let Some(p) = path
                && !crate::parts::same_page_family(p, tp)
                && conflict_target_slug(p) != Some(path_to_slug(tp).as_str())
            {
                // Narrower selector scoped to a specific path: check path match first.
                return false;
            }
        }
        if let Some(mid) = &self.memory_id
            && (memory_id == Some(mid.as_str()) || contains_memory_marker(text, mid))
        {
            return true;
        }
        if let Some(sid) = &self.source_id
            && (source_id == Some(sid.as_str()) || contains_source_marker(text, sid))
        {
            return true;
        }
        if self.matches_text_selector(text) {
            return true;
        }
        false
    }
}

/// Normalizes text into lowercase NFC word tokens with punctuation trimmed for shingle hashing.
fn normalize_shingle_tokens(text: &str) -> Vec<String> {
    let nfc: String = text.nfc().collect::<String>().to_lowercase();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in nfc.chars() {
        let is_token_char = ch == '-'
            || ch == '_'
            || matches!(
                get_general_category(ch),
                Gc::UppercaseLetter
                    | Gc::LowercaseLetter
                    | Gc::TitlecaseLetter
                    | Gc::ModifierLetter
                    | Gc::OtherLetter
                    | Gc::DecimalNumber
                    | Gc::LetterNumber
                    | Gc::OtherNumber
            );
        if is_token_char {
            cur.push(ch);
        } else if !cur.is_empty() {
            let trimmed = cur.trim_matches(|c| c == '-' || c == '_');
            if !trimmed.is_empty() {
                tokens.push(trimmed.to_owned());
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        let trimmed = cur.trim_matches(|c| c == '-' || c == '_');
        if !trimmed.is_empty() {
            tokens.push(trimmed.to_owned());
        }
    }
    tokens
}

/// Computes salted SHA-256 shingle hashes for `phrase`.
///
/// - Phrases with >= 3 normalized tokens emit contiguous 3-word shingles (`w3:...`).
/// - Phrases with 2 tokens emit a 2-word shingle (`w2:...`).
/// - Single-token phrases emit a 1-word shingle (`w1:...`).
pub fn compute_salted_shingles(salt: &str, phrase: &str) -> Vec<String> {
    let tokens = normalize_shingle_tokens(phrase);
    if tokens.is_empty() {
        let ws = normalize_ws(phrase)
            .nfc()
            .collect::<String>()
            .to_lowercase();
        if ws.is_empty() {
            return Vec::new();
        }
        return vec![hash_shingle(salt, "raw", &ws)];
    }

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    match tokens.len() {
        1 => {
            let h = hash_shingle(salt, "w1", &tokens[0]);
            out.push(h);
        }
        2 => {
            let joined = format!("{} {}", tokens[0], tokens[1]);
            out.push(hash_shingle(salt, "w2", &joined));
        }
        _ => {
            for win in tokens.windows(3) {
                let joined = format!("{} {} {}", win[0], win[1], win[2]);
                let h = hash_shingle(salt, "w3", &joined);
                if seen.insert(h.clone()) {
                    out.push(h);
                }
            }
        }
    }
    out
}

/// Checks whether `candidate` contains the forgotten sentence represented by `(salt, target_hashes)`.
pub fn matches_salted_shingles(salt: &str, target_hashes: &[String], candidate: &str) -> bool {
    if target_hashes.is_empty() {
        return false;
    }
    let tokens = normalize_shingle_tokens(candidate);
    if tokens.is_empty() {
        let ws = normalize_ws(candidate)
            .nfc()
            .collect::<String>()
            .to_lowercase();
        if ws.is_empty() {
            return false;
        }
        let h = hash_shingle(salt, "raw", &ws);
        return target_hashes.len() == 1 && target_hashes[0] == h;
    }

    let target_set: BTreeSet<&str> = target_hashes.iter().map(String::as_str).collect();
    let mut matched_set: BTreeSet<String> = BTreeSet::new();

    // Check 1-word, 2-word, and 3-word windows from candidate against target_set.
    for tok in &tokens {
        let h1 = hash_shingle(salt, "w1", tok);
        if target_set.contains(h1.as_str()) {
            matched_set.insert(h1);
        }
    }
    if matched_set.len() == target_set.len() {
        return true;
    }

    for win in tokens.windows(2) {
        let joined = format!("{} {}", win[0], win[1]);
        let h2 = hash_shingle(salt, "w2", &joined);
        if target_set.contains(h2.as_str()) {
            matched_set.insert(h2);
        }
    }
    if matched_set.len() == target_set.len() {
        return true;
    }

    for win in tokens.windows(3) {
        let joined = format!("{} {} {}", win[0], win[1], win[2]);
        let h3 = hash_shingle(salt, "w3", &joined);
        if target_set.contains(h3.as_str()) {
            matched_set.insert(h3);
        }
    }

    let required = if target_set.len() <= 4 {
        target_set.len()
    } else {
        // For longer sentences (>=5 shingles), require at least 75% overlap (rounded up)
        // so minor edits around a forgotten sentence still cannot resurrect it.
        (target_set.len() * 3).div_ceil(4)
    };
    matched_set.len() >= required
}

fn hash_shingle(salt: &str, kind: &str, shingle: &str) -> String {
    let payload = format!("{salt}:{kind}:{shingle}");
    sha256_hex(payload.as_bytes())
}

/// Reads all tombstones from `forgotten.jsonl`.
pub fn read_tombstones(root: &Path) -> Result<Vec<ForgetTombstone>, MemoryError> {
    let Some(raw) = safe_read_to_string(root, Path::new(FORGOTTEN_PATH))? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(ts) = serde_json::from_str::<ForgetTombstone>(trimmed) {
            out.push(ts);
        }
    }
    Ok(out)
}

/// Reads raw non-empty lines of `forgotten.jsonl` for snapshot serialization.
pub fn read_forgotten_lines(root: &Path) -> Result<Vec<String>, MemoryError> {
    let Some(raw) = safe_read_to_string(root, Path::new(FORGOTTEN_PATH))? else {
        return Ok(Vec::new());
    };
    Ok(raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Migrates any legacy v1 plaintext `sentence` tombstones in `forgotten.jsonl` to salted
/// shingle hashes + redacted labels in place, returning the number of migrated entries.
pub fn migrate_legacy_plaintext_tombstones(root: &Path) -> Result<u32, MemoryError> {
    let existing = read_tombstones(root)?;
    let mut migrated: u32 = 0;
    let mut updated = Vec::with_capacity(existing.len());
    for ts in existing {
        if ts.sentence.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            let safe = ts.redacted_for_disk();
            if safe.sentence.is_none() {
                migrated = migrated.saturating_add(1);
            }
            updated.push(safe);
        } else {
            updated.push(ts);
        }
    }
    if migrated > 0 {
        write_tombstones(root, &updated)?;
    }
    Ok(migrated)
}

/// Appends `tombstone` (redacted to salted shingle hashes — zero plaintext sentence) to
/// `forgotten.jsonl` if no identical `tombstone_id` already exists. Returns `true` if newly appended.
pub fn append_tombstone(root: &Path, tombstone: &ForgetTombstone) -> Result<bool, MemoryError> {
    let mut existing = read_tombstones(root)?;
    if existing
        .iter()
        .any(|t| t.tombstone_id == tombstone.tombstone_id)
    {
        return Ok(false);
    }
    existing.push(tombstone.redacted_for_disk());
    write_tombstones(root, &existing)?;
    Ok(true)
}

/// Records that `device_id` has completed local purge for `tombstone_id`.
pub fn record_device_purge_ack(
    root: &Path,
    tombstone_id: &str,
    device_id: &str,
) -> Result<bool, MemoryError> {
    let mut existing = read_tombstones(root)?;
    let mut changed = false;
    for ts in &mut existing {
        if ts.tombstone_id == tombstone_id {
            if ts.purged_devices.insert(device_id.to_owned()) {
                changed = true;
            }
            break;
        }
    }
    if changed {
        write_tombstones(root, &existing)?;
    }
    Ok(changed)
}

/// Merges raw tombstone lines (from a snapshot) into `forgotten.jsonl` deduplicating by `tombstone_id`.
pub fn merge_forgotten_lines(
    root: &Path,
    lines: &[String],
) -> Result<Vec<ForgetTombstone>, MemoryError> {
    let mut existing = read_tombstones(root)?;
    let mut seen: BTreeSet<String> = existing.iter().map(|t| t.tombstone_id.clone()).collect();
    let mut newly_added = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(ts) = serde_json::from_str::<ForgetTombstone>(trimmed) {
            let safe_ts = ts.redacted_for_disk();
            if seen.insert(safe_ts.tombstone_id.clone()) {
                existing.push(safe_ts.clone());
                newly_added.push(safe_ts);
            }
        }
    }
    if !newly_added.is_empty() {
        write_tombstones(root, &existing)?;
    }
    Ok(newly_added)
}

fn write_tombstones(root: &Path, tombstones: &[ForgetTombstone]) -> Result<(), MemoryError> {
    let mut out = String::new();
    for ts in tombstones {
        out.push_str(&serde_json::to_string(ts)?);
        out.push('\n');
    }
    atomic_write(root, Path::new(FORGOTTEN_PATH), out.as_bytes())
}

/// Checks anti-resurrection against all tombstones for a candidate write/remember.
pub fn check_anti_resurrection<'a>(
    tombstones: &'a [ForgetTombstone],
    path: Option<&str>,
    memory_id: Option<&str>,
    source_id: Option<&str>,
    text: &str,
) -> Option<&'a ForgetTombstone> {
    tombstones
        .iter()
        .find(|ts| ts.matches_item(path, memory_id, source_id, text))
}

/// Returns `true` if a remote Put or snapshot file on `logical_path` with `(hlc, origin)` is
/// strictly older than an existing whole-path forget tombstone for that path.
pub fn is_superseded_by_whole_path_tombstone(
    tombstones: &[ForgetTombstone],
    logical_path: &str,
    hlc: &MemoryHlc,
    origin: &str,
) -> bool {
    tombstones.iter().any(|ts| {
        ts.is_whole_path_tombstone()
            && ts.path.as_deref() == Some(logical_path)
            && ts
                .hlc
                .as_ref()
                .zip(ts.origin.as_deref())
                .is_some_and(|(f_hlc, f_origin)| {
                    crate::hlc::compare_hlc_origin(hlc, origin, f_hlc, f_origin)
                        == std::cmp::Ordering::Less
                })
    })
}

/// Scrubs content against ALL tombstones in `forgotten.jsonl`.
/// Returns `None` if the entire path is tombstoned or if scrubbing empties the file.
pub fn scrub_content_against_tombstones(
    tombstones: &[ForgetTombstone],
    logical_path: &str,
    content: &str,
) -> Option<String> {
    let mut cur = content.to_owned();
    for ts in tombstones {
        if let Some(tp) = &ts.path {
            if ts.is_whole_path_tombstone() {
                if (logical_path == tp
                    || conflict_target_slug(logical_path) == Some(path_to_slug(tp).as_str()))
                    && let Some(ref forgotten_sha) = ts.content_sha256
                    && sha256_hex(cur.as_bytes()) == *forgotten_sha
                {
                    return None;
                }
                continue;
            }
            if !crate::parts::same_page_family(logical_path, tp)
                && conflict_target_slug(logical_path) != Some(path_to_slug(tp).as_str())
            {
                continue;
            }
        }
        let (next, _) = scrub_markdown_for_tombstone(&cur, ts);
        cur = next;
        if !has_substantive_markdown_content(&cur) {
            return None;
        }
    }
    Some(cur)
}

/// Summary of filesystem/history purge performed by `purge_files_and_history`.
#[derive(Debug, Default)]
pub struct FilePurgeOutcome {
    pub removed_files: Vec<String>,
    pub updated_files: Vec<String>,
    pub removed_conflicts: u32,
    pub scrubbed_history_entries: u32,
    pub touched_episodic_dates: BTreeSet<String>,
}

/// Which private `threads/*.md` files a forget pass may inspect and purge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadPurgeScope<'a> {
    /// Local UI/owner forget: may purge across all local threads.
    All,
    /// Local MCP thread caller: may only inspect its own `threads/<tid>.md`.
    OnlyThread(&'a str),
    /// Remote synced forget from another device: never touches local device-private `threads/*.md`.
    None,
}

/// Controls which private `bots/<botId>/*` files and bot history a forget operation may purge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotPurgeScope<'a> {
    /// Purge across all bot directories (UI / admin / remote sync).
    All,
    /// Purge only `bots/<bot_id>/*` (in addition to allowed non-bot files); strictly skip every
    /// other bot's files, episodic shards, and history.
    OnlyBot(&'a str),
    /// Strictly skip all `bots/*` files and bot history (non-bot MCP thread caller).
    None,
}

/// Purges every matching file (including `machines/`, `companies/`, `bots/`), episodic shard
/// (both `.md` and `.jsonl`), conflict file, `.history/<pageId>.jsonl`, and `.history/runs.jsonl`
/// entry across the memory store according to `thread_scope`.
pub fn purge_files_and_history(
    root: &Path,
    tombstone: &ForgetTombstone,
    thread_scope: ThreadPurgeScope<'_>,
    preserve_canonical_path: Option<&str>,
) -> Result<FilePurgeOutcome, MemoryError> {
    purge_files_and_history_with_bot_scope(
        root,
        tombstone,
        thread_scope,
        BotPurgeScope::All,
        preserve_canonical_path,
    )
}

/// Purges matching files, episodic shards, conflicts, and `.history/` according to both
/// `thread_scope` and `bot_scope`.
pub fn purge_files_and_history_with_bot_scope(
    root: &Path,
    tombstone: &ForgetTombstone,
    thread_scope: ThreadPurgeScope<'_>,
    bot_scope: BotPurgeScope<'_>,
    preserve_canonical_path: Option<&str>,
) -> Result<FilePurgeOutcome, MemoryError> {
    let mut outcome = FilePurgeOutcome::default();
    let allowed_thread_file = match thread_scope {
        ThreadPurgeScope::OnlyThread(tid) => Some(format!("threads/{tid}.md")),
        _ => None,
    };
    let allowed_thread_slug = allowed_thread_file.as_deref().map(path_to_slug);

    // Track page IDs of affected paths so page-ID-keyed `.history/<pageId>.jsonl` files are
    // scrubbed accurately even after renames or whole-path forgets.
    let mut affected_page_ids: BTreeSet<String> = BTreeSet::new();
    if let Some(ref pid) = tombstone.page_id {
        affected_page_ids.insert(pid.clone());
    }

    // 1. Collect all user-visible markdown files (L1 + scoped pages + bots) and conflict files.
    let mut md_files = Vec::new();
    for &l1 in L1_FILES {
        if resolve_no_symlinks(root, Path::new(l1))?.exists() {
            md_files.push((l1.to_owned(), false));
        }
    }
    for dir_name in [
        "projects",
        "machines",
        "companies",
        "concepts",
        "agent",
        "people",
        "sites",
        "threads",
    ] {
        if dir_name == "threads" && matches!(thread_scope, ThreadPurgeScope::None) {
            continue;
        }
        let dir = resolve_no_symlinks(root, Path::new(dir_name))?;
        if dir.exists() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.ends_with(".md") && !name.starts_with('.') {
                    let rel = format!("{dir_name}/{name}");
                    if dir_name == "threads"
                        && let Some(ref own) = allowed_thread_file
                        && rel != *own
                    {
                        continue;
                    }
                    md_files.push((rel, false));
                }
            }
        }
        // Page family members (`<dir>/<stem>/part-<n>.md`, `<dir>/<stem>/history.md`); never
        // under `threads/`.
        for rel in crate::parts::list_member_pages(root, dir_name)? {
            md_files.push((rel, false));
        }
    }

    // Bot files: `bots/<botId>/MEMORY.md` and `bots/<botId>/routines/<routineId>.md`
    let mut bot_episodic_shards: Vec<(String, String, String)> = Vec::new();
    let bots_dir = resolve_no_symlinks(root, Path::new("bots"))?;
    if bots_dir.exists() && !matches!(bot_scope, BotPurgeScope::None) {
        for bot_entry in fs::read_dir(&bots_dir)? {
            let bot_entry = bot_entry?;
            if !bot_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(bot_id) = bot_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if bot_id.starts_with('.') {
                continue;
            }
            if let BotPurgeScope::OnlyBot(allowed_bot) = bot_scope
                && bot_id != allowed_bot
            {
                continue;
            }
            let bot_mem_rel = format!("bots/{bot_id}/MEMORY.md");
            if resolve_no_symlinks(root, Path::new(&bot_mem_rel))?.exists() {
                md_files.push((bot_mem_rel, false));
            }
            let routines_rel = Path::new("bots").join(&bot_id).join("routines");
            let routines_dir = resolve_no_symlinks(root, &routines_rel)?;
            if routines_dir.exists() {
                for r_entry in fs::read_dir(&routines_dir)? {
                    let r_entry = r_entry?;
                    let Some(rname) = r_entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    if rname.ends_with(".md") && !rname.starts_with('.') {
                        md_files.push((format!("bots/{bot_id}/routines/{rname}"), false));
                    }
                }
            }
            let bot_ep_rel = Path::new("bots").join(&bot_id).join("episodic");
            let bot_ep_dir = resolve_no_symlinks(root, &bot_ep_rel)?;
            if bot_ep_dir.exists() {
                collect_episodic_shards_under(
                    &bot_ep_dir,
                    &format!("bots/{bot_id}/episodic"),
                    &mut bot_episodic_shards,
                )?;
            }
        }
    }

    // Conflict files: conflicts/<slug>/<file>.md
    let conflicts_dir = resolve_no_symlinks(root, Path::new("conflicts"))?;
    if conflicts_dir.exists() {
        for slug_entry in fs::read_dir(&conflicts_dir)? {
            let slug_entry = slug_entry?;
            if !slug_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(slug) = slug_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if slug.starts_with('.') {
                continue;
            }
            for file_entry in fs::read_dir(slug_entry.path())? {
                let file_entry = file_entry?;
                let Some(fname) = file_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if fname.ends_with(".md") && !fname.starts_with('.') {
                    md_files.push((format!("conflicts/{slug}/{fname}"), true));
                }
            }
        }
    }

    // Process markdown + conflict files.
    for (rel_path, is_conflict) in md_files {
        if tombstone.is_whole_path_tombstone() {
            if let Some(tp) = &tombstone.path {
                if !is_conflict && preserve_canonical_path == Some(rel_path.as_str()) {
                    continue;
                }
                // Forgetting a whole page also forgets its part and history pages.
                let path_match = rel_path == *tp
                    || (!is_conflict
                        && crate::parts::parse_member_path(&rel_path).is_some()
                        && crate::parts::page_family_root(&rel_path) == *tp)
                    || (is_conflict
                        && conflict_target_slug(&rel_path) == Some(path_to_slug(tp).as_str()));
                if path_match {
                    if let Ok(Some(content)) = safe_read_to_string(root, Path::new(&rel_path)) {
                        affected_page_ids.insert(page_id_for_doc(&rel_path, &content));
                        if is_conflict
                            && preserve_canonical_path.is_some()
                            && let Some(ref forgotten_sha) = tombstone.content_sha256
                            && sha256_hex(content.as_bytes()) != *forgotten_sha
                        {
                            continue;
                        }
                    }
                    if atomic_remove(root, Path::new(&rel_path))? {
                        if is_conflict {
                            outcome.removed_conflicts = outcome.removed_conflicts.saturating_add(1);
                        }
                        outcome.removed_files.push(rel_path);
                    }
                    continue;
                }
            }
            continue;
        }

        // If tombstone scopes a narrower selector to a specific page, skip unrelated files (the
        // page's part and history pages hold the same page's claims).
        if let Some(tp) = &tombstone.path
            && !crate::parts::same_page_family(&rel_path, tp)
            && !(is_conflict && conflict_target_slug(&rel_path) == Some(path_to_slug(tp).as_str()))
        {
            continue;
        }

        let Some(raw) = safe_read_to_string(root, Path::new(&rel_path))? else {
            continue;
        };
        let (scrubbed, changed) = scrub_markdown_for_tombstone(&raw, tombstone);
        if !changed {
            continue;
        }
        affected_page_ids.insert(page_id_for_doc(&rel_path, &raw));
        if !has_substantive_markdown_content(&scrubbed) {
            if atomic_remove(root, Path::new(&rel_path))? {
                if is_conflict {
                    outcome.removed_conflicts = outcome.removed_conflicts.saturating_add(1);
                }
                outcome.removed_files.push(rel_path);
            }
        } else {
            atomic_write(root, Path::new(&rel_path), scrubbed.as_bytes())?;
            outcome.updated_files.push(rel_path);
        }
    }

    // 2. Process episodic shards: both `.md` and `.jsonl` under `episodic/` and `bots/*/episodic/`.
    let mut all_episodic_shards: Vec<(String, String, String)> = Vec::new();
    let episodic_dir = resolve_no_symlinks(root, Path::new("episodic"))?;
    if episodic_dir.exists() {
        collect_episodic_shards_under(&episodic_dir, "episodic", &mut all_episodic_shards)?;
    }
    all_episodic_shards.extend(bot_episodic_shards);

    for (rel_path, date, fname) in all_episodic_shards {
        let Some(raw) = safe_read_to_string(root, Path::new(&rel_path))? else {
            continue;
        };

        if tombstone.is_whole_path_tombstone()
            && tombstone.path.as_deref() == Some(rel_path.as_str())
        {
            let is_bot_shard = rel_path.starts_with("bots/");
            if atomic_remove(root, Path::new(&rel_path))? {
                outcome.removed_files.push(rel_path);
                if !is_bot_shard {
                    outcome.touched_episodic_dates.insert(date.clone());
                }
            }
            continue;
        }

        let is_bot_shard = rel_path.starts_with("bots/");

        if fname.ends_with(".jsonl") {
            let mut kept_lines = Vec::new();
            let mut changed = false;
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<EpisodicRecord>(trimmed) {
                    Ok(rec) => {
                        let matched = tombstone.matches_item(
                            rec.path.as_deref().or(Some(rel_path.as_str())),
                            Some(&rec.id),
                            rec.source_id.as_deref(),
                            &rec.text,
                        );
                        if matched {
                            changed = true;
                        } else {
                            kept_lines.push(trimmed.to_owned());
                        }
                    }
                    Err(_) => {
                        if tombstone.matches_item(Some(&rel_path), None, None, trimmed) {
                            changed = true;
                        } else {
                            kept_lines.push(trimmed.to_owned());
                        }
                    }
                }
            }
            if changed {
                if !is_bot_shard {
                    outcome.touched_episodic_dates.insert(date.clone());
                }
                if kept_lines.is_empty() {
                    if atomic_remove(root, Path::new(&rel_path))? {
                        outcome.removed_files.push(rel_path);
                    }
                } else {
                    let mut out = kept_lines.join("\n");
                    out.push('\n');
                    atomic_write(root, Path::new(&rel_path), out.as_bytes())?;
                    outcome.updated_files.push(rel_path);
                }
            }
        } else if fname.ends_with(".md") {
            let device_id = fname.trim_end_matches(".md");
            let parsed = parse_shard_records(&raw, &rel_path);
            let mut kept_records = Vec::with_capacity(parsed.len());
            let mut changed = false;
            for rec in parsed {
                let matched = tombstone.matches_item(
                    rec.path.as_deref().or(Some(rel_path.as_str())),
                    Some(&rec.id),
                    rec.source_id.as_deref(),
                    &rec.text,
                );
                if matched {
                    changed = true;
                } else {
                    kept_records.push(rec);
                }
            }
            if changed {
                if !is_bot_shard {
                    outcome.touched_episodic_dates.insert(date.clone());
                }
                if kept_records.is_empty() {
                    if atomic_remove(root, Path::new(&rel_path))? {
                        outcome.removed_files.push(rel_path);
                    }
                } else {
                    let rendered = render_markdown_shard(&date, device_id, &kept_records);
                    atomic_write(root, Path::new(&rel_path), rendered.as_bytes())?;
                    outcome.updated_files.push(rel_path);
                }
            }
        }
    }

    // 3. Scrub per-page `.history/<pageId>.jsonl`
    let target_slug = tombstone.path.as_deref().map(path_to_slug);
    let page_scrubbed = scrub_all_history_records(root, |key, rec| {
        let is_thread_hist = key.starts_with("threads__")
            || rec
                .path
                .as_deref()
                .is_some_and(|p| p.starts_with("threads/"));
        if is_thread_hist {
            match thread_scope {
                ThreadPurgeScope::None => return false,
                ThreadPurgeScope::OnlyThread(_) => {
                    let own_path = allowed_thread_file.as_deref();
                    let matches_own = allowed_thread_slug.as_deref() == Some(key)
                        || (own_path.is_some() && rec.path.as_deref() == own_path);
                    if !matches_own {
                        return false;
                    }
                }
                ThreadPurgeScope::All => {}
            }
        }
        let bot_owner_from_path = rec
            .path
            .as_deref()
            .and_then(|p| p.strip_prefix("bots/"))
            .and_then(|rest| rest.split('/').next());
        let bot_owner_from_key = key
            .strip_prefix("bots__")
            .and_then(|rest| rest.split("__").next());
        if let Some(bot_owner) = bot_owner_from_path.or(bot_owner_from_key) {
            match bot_scope {
                BotPurgeScope::All => {}
                BotPurgeScope::OnlyBot(allowed) if bot_owner == allowed => {}
                BotPurgeScope::OnlyBot(_) | BotPurgeScope::None => return false,
            }
        }
        if tombstone.is_whole_path_tombstone() {
            let key_matches = target_slug.as_deref() == Some(key)
                || affected_page_ids.contains(key)
                || (tombstone.path.is_some() && rec.path.as_deref() == tombstone.path.as_deref());
            if !key_matches {
                return false;
            }
            if preserve_canonical_path.is_some()
                && let Some(ref forgotten_sha) = tombstone.content_sha256
            {
                return sha256_hex(rec.content.as_bytes()) == *forgotten_sha;
            }
            return true;
        }
        if let Some(ref ts_path) = tombstone.path {
            let path_match = target_slug.as_deref() == Some(key)
                || affected_page_ids.contains(key)
                || rec
                    .path
                    .as_deref()
                    .is_some_and(|p| crate::parts::same_page_family(p, ts_path));
            if !path_match {
                return false;
            }
        }
        tombstone.matches_item(None, None, rec.source.as_deref(), &rec.content)
    })?;

    // 4. Scrub `.history/runs.jsonl` diffs and summaries so forgotten text never lingers in run diffs!
    let runs_scrubbed = scrub_runs_ledger(
        root,
        |_run, diff| {
            if diff.path.starts_with("threads/") {
                match thread_scope {
                    ThreadPurgeScope::None => return false,
                    ThreadPurgeScope::OnlyThread(_)
                        if allowed_thread_file.as_deref() != Some(diff.path.as_str()) =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
            if tombstone.is_whole_path_tombstone() {
                return tombstone.path.as_deref() == Some(diff.path.as_str())
                    || affected_page_ids.contains(&diff.page_id);
            }
            if let Some(ref tp) = tombstone.path
                && !crate::parts::same_page_family(&diff.path, tp)
                && !affected_page_ids.contains(&diff.page_id)
            {
                return false;
            }
            tombstone.matches_item(None, None, None, &diff.unified_diff)
        },
        |run| tombstone.matches_text_selector(&run.summary),
    )?;

    outcome.scrubbed_history_entries = page_scrubbed.saturating_add(runs_scrubbed);
    outcome.removed_files.sort();
    outcome.updated_files.sort();
    Ok(outcome)
}

fn collect_episodic_shards_under(
    episodic_dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, String, String)>,
) -> Result<(), MemoryError> {
    for date_entry in fs::read_dir(episodic_dir)? {
        let date_entry = date_entry?;
        if !date_entry.file_type()?.is_dir() {
            continue;
        }
        let Some(date) = date_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if date.starts_with('.') {
            continue;
        }
        for shard_entry in fs::read_dir(date_entry.path())? {
            let shard_entry = shard_entry?;
            let Some(fname) = shard_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if fname.starts_with('.') || (!fname.ends_with(".md") && !fname.ends_with(".jsonl")) {
                continue;
            }
            let rel_path = format!("{prefix}/{date}/{fname}");
            out.push((rel_path, date.clone(), fname));
        }
    }
    Ok(())
}

/// Scrubs matching blocks or lines from markdown content according to `tombstone`.
/// Returns `(new_content, changed)`.
pub fn scrub_markdown_for_tombstone(content: &str, tombstone: &ForgetTombstone) -> (String, bool) {
    let lines: Vec<&str> = content.lines().collect();
    let mut keep: Vec<bool> = vec![true; lines.len()];
    let mut changed = false;

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Structured memory block: `<!-- mem:<id> ... -->` or `<!-- fact:... -->` followed by body lines.
        if (trimmed.starts_with("<!-- mem:") || trimmed.starts_with("<!-- fact:"))
            && trimmed.ends_with("-->")
        {
            let block_end = find_block_end(&lines, i);
            let block_text = lines[i..block_end].join("\n");
            let block_matches = tombstone
                .memory_id
                .as_deref()
                .is_some_and(|mid| contains_memory_marker(trimmed, mid))
                || tombstone
                    .source_id
                    .as_deref()
                    .is_some_and(|sid| contains_source_marker(trimmed, sid))
                || tombstone.matches_text_selector(&block_text);
            if block_matches {
                for slot in &mut keep[i..block_end] {
                    *slot = false;
                }
                changed = true;
                i = block_end;
                continue;
            }
        }

        // Plain line match (memory_id, source_id, salted shingles, or legacy sentence).
        let line_matches = tombstone
            .memory_id
            .as_deref()
            .is_some_and(|mid| contains_memory_marker(line, mid))
            || tombstone
                .source_id
                .as_deref()
                .is_some_and(|sid| contains_source_marker(line, sid))
            || tombstone.matches_text_selector(line);

        if line_matches {
            keep[i] = false;
            changed = true;
            // If immediately preceded by a `<!-- mem:... -->` or `<!-- fact:... -->` comment line, remove it if orphaned.
            if i > 0
                && (lines[i - 1].trim().starts_with("<!-- mem:")
                    || lines[i - 1].trim().starts_with("<!-- fact:"))
            {
                keep[i - 1] = false;
            }
        }

        i += 1;
    }

    if !changed {
        return (content.to_owned(), false);
    }

    let kept: Vec<&str> = lines
        .into_iter()
        .zip(keep)
        .filter_map(|(l, k)| k.then_some(l))
        .collect();

    // Collapse excessive leading/trailing blank lines cleanly.
    let mut out = kept.join("\n").trim().to_owned();
    if !out.is_empty() {
        out.push('\n');
    }
    (out, true)
}

fn find_block_end(lines: &[&str], start: usize) -> usize {
    let mut j = start + 1;
    while j < lines.len() {
        let t = lines[j].trim();
        if t.is_empty()
            || t.starts_with("<!-- mem:")
            || t.starts_with("<!-- fact:")
            || t.starts_with('#')
        {
            break;
        }
        j += 1;
    }
    j
}

pub fn contains_memory_marker(text: &str, memory_id: &str) -> bool {
    let needle = format!("mem:{memory_id}");
    find_delimited_token(text, &needle)
}

pub fn contains_source_marker(text: &str, source_id: &str) -> bool {
    let needle = format!("src:{source_id}");
    find_delimited_token(text, &needle)
}

fn find_delimited_token(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let before_ok = abs == 0
            || !haystack[..abs]
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let after_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn has_substantive_markdown_content(content: &str) -> bool {
    let fm = crate::io::parse_frontmatter(content);
    let body = &content[fm.body_start_offset.min(content.len())..];
    body.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with('#')
    })
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Checks whether a serialized `MemorySyncOp` payload matches `tombstone` (for unACKed op purge).
pub fn op_matches_tombstone(path: &str, body: Option<&str>, tombstone: &ForgetTombstone) -> bool {
    if tombstone.is_whole_path_tombstone() {
        if let Some(tp) = &tombstone.path {
            return path == tp
                || (crate::parts::parse_member_path(path).is_some()
                    && crate::parts::page_family_root(path) == *tp)
                || conflict_target_slug(path) == Some(path_to_slug(tp).as_str());
        }
        return false;
    }
    if let Some(tp) = &tombstone.path
        && !crate::parts::same_page_family(path, tp)
        && conflict_target_slug(path) != Some(path_to_slug(tp).as_str())
    {
        return false;
    }
    let body_text = body.unwrap_or("");
    tombstone.matches_item(Some(path), None, None, body_text)
}
