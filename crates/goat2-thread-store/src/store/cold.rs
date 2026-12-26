//! Cold storage for idle threads: the history before the last checkpoint is sealed into a zstd
//! segment (the compaction machinery, [Store::compact], at a lower size), and the tool output and
//! patch blobs the log points at are packed into one indexed zstd file ([crate::blob::pack]).
//!
//! Neither step changes what any read returns: segments are read by every history path already,
//! and [crate::blob::read_blob] falls back to the pack for a blob whose loose file is gone. Only
//! blobs that `item.completed` lines name as their `blob` are packed; attachments, uploads and
//! any file named by another reference stay loose files, because hosts and engines open those by
//! path. Both steps run only when no run is active and the thread has been idle for the policy's
//! time, and the pack is written, read back, synced and renamed before a loose file is unlinked.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use serde_json::Value;

use super::*;
use crate::blob::pack;

/// When a thread counts as cold, and how small a log is left as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColdPolicy {
    /// A thread is cold once its card has not changed for this long.
    pub min_idle: Duration,
    /// An archived thread is cold once its card has not changed for this long.
    pub archived_min_idle: Duration,
    /// A hot log with fewer bytes of lines than this is not sealed.
    pub seal_min_log_bytes: u64,
}

impl Default for ColdPolicy {
    fn default() -> Self {
        Self {
            min_idle: Duration::from_secs(24 * 60 * 60),
            archived_min_idle: Duration::from_secs(24 * 60 * 60),
            seal_min_log_bytes: 64 * 1024,
        }
    }
}

/// What [Store::compact_cold_thread] did to one thread.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColdReport {
    pub thread_id: String,
    /// Why the thread was left as it was, when it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// The history before the last checkpoint moved into a sealed segment.
    pub log_sealed: bool,
    /// Bytes of `goat.jsonl` and its sealed segments before and after.
    pub log_bytes_before: u64,
    pub log_bytes_after: u64,
    /// Blobs newly written into the pack, and their bytes.
    pub blobs_packed: u64,
    pub blob_bytes_packed: u64,
    /// Loose blob files unlinked because the pack holds them, and their bytes.
    pub loose_files_removed: u64,
    pub loose_bytes_removed: u64,
    /// Loose files left as they are (attachments, uploads, unreferenced files).
    pub loose_files_kept: u64,
    /// Size of the thread's pack afterwards (0: none).
    pub pack_bytes: u64,
}

/// A pack rewrite holds the thread's packed blobs in memory; a thread with more than this is
/// left loose (reported) rather than risk a large allocation in the background.
const MAX_PACK_REWRITE_BYTES: u64 = 256 * 1024 * 1024;

/// Which threads are finished, by the head they were finished at. Kept beside the threads, so a new
/// start does not check them all again; losing the file only costs that check.
#[derive(Debug, Default)]
pub(super) struct ColdLog(Mutex<Option<HashMap<String, u64>>>);

/// The name carries the version: a build that packs or seals more starts a new file.
const COLD_LOG_FILE: &str = "cold-threads-v1.jsonl";

#[derive(Serialize, serde::Deserialize)]
struct ColdLine {
    thread: String,
    seq: u64,
}

impl ColdLog {
    fn read(path: &Path) -> HashMap<String, u64> {
        let text = fs::read_to_string(path).unwrap_or_default();
        let lines = text.lines().count();
        // The last line of a thread counts; a line cut short by a crash is no line.
        let done: HashMap<String, u64> = text
            .lines()
            .filter_map(|line| serde_json::from_str::<ColdLine>(line).ok())
            .map(|line| (line.thread, line.seq))
            .collect();
        if lines > 2 * done.len() + 1_000 {
            let mut text = String::new();
            for (thread, seq) in &done {
                let line = ColdLine {
                    thread: thread.clone(),
                    seq: *seq,
                };
                text.push_str(&serde_json::to_string(&line).unwrap_or_default());
                text.push('\n');
            }
            let next = path.with_extension("jsonl.tmp");
            // When this fails the longer file stays and is as good.
            let _ = fs::write(&next, text).and_then(|()| fs::rename(&next, path));
        }
        done
    }

    fn with<T>(&self, root: &Path, read: impl FnOnce(&mut HashMap<String, u64>) -> T) -> T {
        let mut done = lock(&self.0);
        read(done.get_or_insert_with(|| Self::read(&root.join(COLD_LOG_FILE))))
    }

    /// A thread that comes back under this id at the same head is another one.
    pub(super) fn deleted(&self, root: &Path, id: &ThreadId) {
        if self.with(root, |done| done.contains_key(id.as_str())) {
            self.finished(root, id, u64::MAX);
        }
    }

    fn finished(&self, root: &Path, id: &ThreadId, seq: u64) {
        use std::io::Write;
        self.with(root, |done| {
            if done.insert(id.to_string(), seq) == Some(seq) {
                return;
            }
            let line = ColdLine {
                thread: id.to_string(),
                seq,
            };
            // Not recorded: the next start checks this thread once more.
            let _ = serde_json::to_string(&line)
                .map_err(std::io::Error::other)
                .and_then(|line| {
                    fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(root.join(COLD_LOG_FILE))?
                        .write_all(format!("{line}\n").as_bytes())
                });
        });
    }
}

impl Store {
    /// Threads that look cold now under `policy` and were not already made cold at their current
    /// head ([ColdLog]): those with tool output and no pack yet first, then the rest, each oldest
    /// change first.
    pub fn cold_candidates(&self, policy: &ColdPolicy) -> Vec<ThreadId> {
        // A read-only store compacts nothing.
        if self.read_only.is_some() {
            return Vec::new();
        }
        let now = time::OffsetDateTime::now_utc();
        let mut ids: Vec<(String, ThreadId)> = lock(&self.shared)
            .cards
            .values()
            .filter(|card| idle_reason(card, policy, now).is_none())
            .map(|card| (card.updated_at.clone(), card.id.clone()))
            .collect();
        ids.sort();
        let ids: Vec<ThreadId> = ids
            .into_iter()
            .filter(|(_, id)| {
                self.slot(id).is_some_and(|entry| {
                    let slot = lock(&entry);
                    !slot.is_deleted() && slot.cold_seq != Some(slot.card.applied_seq)
                })
            })
            .filter(|(_, id)| {
                let seq = self.slot(id).map(|entry| lock(&entry).card.applied_seq);
                let done = |done: &mut HashMap<String, u64>| done.get(id.as_str()).copied();
                seq.is_none() || self.cold_log.with(&self.root, done) != seq
            })
            .map(|(_, id)| id)
            .collect();
        let (mut first, rest): (Vec<_>, Vec<_>) =
            ids.into_iter().partition(|id| self.never_packed(id));
        first.extend(rest);
        first
    }

    /// Whether the thread keeps tool output and has no pack yet (two file checks, no lock held
    /// across them).
    fn never_packed(&self, id: &ThreadId) -> bool {
        let Some(entry) = self.slot(id) else {
            return false;
        };
        let blobs = lock(&entry).dir.join(blob::BLOB_DIR);
        blobs.is_dir() && !blobs.join(pack::PACK_FILE).exists()
    }

    /// Seal the history and pack the blobs of thread `id` when it is cold under `policy`. A
    /// thread that is not cold, or a step that cannot run safely now, is reported in `skipped`
    /// and left as it was. Errors are I/O or log problems; nothing a read returns changes either
    /// way.
    pub fn compact_cold_thread(&self, id: &ThreadId, policy: &ColdPolicy) -> Result<ColdReport> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut report = ColdReport {
            thread_id: id.to_string(),
            ..ColdReport::default()
        };
        let (plan, before_id, head) = {
            let mut slot = lock(&entry);
            if slot.is_deleted() {
                return Err(StoreError::ThreadMissing(id.to_string()));
            }
            self.read_only_refusal(&slot.id)?;
            self.ensure_ready(&mut slot)?;
            let now = time::OffsetDateTime::now_utc();
            if let Some(reason) = cold_refusal(&slot, policy, now) {
                report.skipped = Some(reason);
                return Ok(report);
            }
            report.log_bytes_before = log_bytes(&slot.dir)?;
            let plan = self.cold_seal_plan(&mut slot, policy)?;
            (plan, slot.log_file_id, slot.card.applied_seq)
        };
        let attempted_seal = plan.is_some();
        if let Some(plan) = plan {
            self.compact(&entry, plan);
        }
        let mut slot = lock(&entry);
        if slot.is_deleted() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        if slot.compacting {
            report.skipped = Some("a compaction of the thread is still running".into());
            return Ok(report);
        }
        report.log_sealed = before_id.is_some() && slot.log_file_id != before_id;
        // The seal ran without the lock: the thread may have taken new lines (a run may have
        // started) meanwhile. Then it is not cold any more and nothing is packed now.
        let now = time::OffsetDateTime::now_utc();
        if slot.card.applied_seq != head || cold_refusal(&slot, policy, now).is_some() {
            report.skipped = Some("the thread changed while its history was sealed".into());
            report.log_bytes_after = log_bytes(&slot.dir)?;
            return Ok(report);
        }
        // V + LH: the same gate every write into a thread folder passes.
        self.write_gate(&mut slot)?;
        if attempted_seal && !report.log_sealed {
            report.skipped = Some("the hot log could not be replaced".into());
            report.log_bytes_after = log_bytes(&slot.dir)?;
            return Ok(report);
        }
        self.pack_blobs_locked(&slot, &mut report)?;
        report.log_bytes_after = log_bytes(&slot.dir)?;
        if report.skipped.is_none() {
            slot.cold_seq = Some(slot.card.applied_seq);
            self.cold_log
                .finished(&self.root, id, slot.card.applied_seq);
        }
        Ok(report)
    }

    /// A compaction plan that cuts at the newest complete checkpoint of the hot file, when the
    /// lines before it are worth sealing. Sets [Slot::compacting] when it returns a plan.
    fn cold_seal_plan(
        &self,
        slot: &mut Slot,
        policy: &ColdPolicy,
    ) -> Result<Option<CompactionPlan>> {
        let Some(log_id) = slot.log_file_id else {
            return Ok(None);
        };
        if !matches!(slot.health, Health::Ready)
            || slot.len.saturating_sub(slot.header_end) < policy.seal_min_log_bytes
        {
            return Ok(None);
        }
        let path = slot.log_path();
        let file = self.open_log_read(&path)?;
        if self.handle_identity(&file, &path) != Some(log_id) {
            return Ok(None);
        }
        let id = slot.id.to_string();
        let mut newest: Option<(u64, u64, bool)> = None;
        log::scan_back(
            &file,
            slot.header_end,
            slot.len,
            |start, raw| -> Result<bool> {
                let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
                    thread: id.clone(),
                    detail,
                })?;
                if let Parsed::Event(line) = &parsed
                    && let LogEvent::Checkpoint(cp) = &line.event
                    && line::checkpoint_is_complete(raw)
                {
                    newest = Some((line.seq, start, cp.fold.active_run_id.is_none()));
                    return Ok(false);
                }
                Ok(true)
            },
        )?;
        let Some((cut_seq, cut, settled)) = newest else {
            return Ok(None);
        };
        // Nothing before the checkpoint to seal, or a checkpoint taken inside a run.
        if !settled || cut <= slot.header_end {
            return Ok(None);
        }
        slot.compacting = true;
        Ok(Some(CompactionPlan {
            dir: slot.dir.clone(),
            header_end: slot.header_end,
            cut,
            cut_seq,
            checkpoint_bytes: 0,
            log_id,
        }))
    }

    /// Pack the loose blobs `item.completed` lines name into the thread's pack, then unlink them.
    /// The caller holds the thread's lock and passed the write gate.
    fn pack_blobs_locked(&self, slot: &Slot, report: &mut ColdReport) -> Result<()> {
        let blobs_dir = slot.dir.join(blob::BLOB_DIR);
        match fs::symlink_metadata(&blobs_dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                report.skipped = Some("blobs is not a plain folder".into());
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        }
        pack::remove_partials(&blobs_dir)?;
        let (loose, skipped_legacy) = loose_text_blobs(&blobs_dir)?;
        let existing = match pack::Pack::open(&slot.dir) {
            Ok(existing) => existing,
            Err(e) => {
                // A pack that does not read back is left for a person: nothing is changed.
                report.skipped = Some(format!("the thread's blob pack cannot be read: {e}"));
                report.loose_files_kept = skipped_legacy + loose.len() as u64;
                return Ok(());
            }
        };
        if loose.is_empty() {
            report.loose_files_kept = skipped_legacy;
            report.pack_bytes = pack_size(&blobs_dir);
            return Ok(());
        }
        let refs = self.blob_refs(slot)?;
        let mut candidates: Vec<(&String, u64)> = Vec::new();
        for (name, size) in &loose {
            if refs.other.contains(name) {
                continue;
            }
            if refs.items.get(name) == Some(&Some(*size)) {
                candidates.push((name, *size));
            }
        }
        report.loose_files_kept = skipped_legacy + (loose.len() - candidates.len()) as u64;
        if candidates.is_empty() {
            report.pack_bytes = pack_size(&blobs_dir);
            return Ok(());
        }
        let mut total: u64 = candidates.iter().map(|(_, size)| *size).sum();
        let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        if let Some(mut existing) = existing {
            total += existing
                .names()
                .filter_map(|name| existing.len_of(name))
                .sum::<u64>();
            if total > MAX_PACK_REWRITE_BYTES {
                report.skipped = Some(format!(
                    "{total} bytes of blobs is too many to pack at once"
                ));
                report.loose_files_kept = skipped_legacy + loose.len() as u64;
                return Ok(());
            }
            match existing.read_all() {
                Ok(all) => blobs = all,
                Err(e) => {
                    report.skipped = Some(format!("the thread's blob pack cannot be read: {e}"));
                    report.loose_files_kept = skipped_legacy + loose.len() as u64;
                    return Ok(());
                }
            }
        } else if total > MAX_PACK_REWRITE_BYTES {
            report.skipped = Some(format!(
                "{total} bytes of blobs is too many to pack at once"
            ));
            report.loose_files_kept = skipped_legacy + loose.len() as u64;
            return Ok(());
        }
        let mut unlink: Vec<(String, u64)> = Vec::new();
        let mut added = false;
        for (name, size) in candidates {
            let bytes = blob::read_loose(&slot.dir, name)?;
            if bytes.len() as u64 != size {
                report.loose_files_kept += 1;
                continue;
            }
            match blobs.get(name) {
                // Packed before a crash stopped the unlink: the pack already holds these bytes.
                Some(held) if *held == bytes => unlink.push((name.clone(), size)),
                // Never replace packed bytes with different ones; the loose file stays.
                Some(_) => report.loose_files_kept += 1,
                // Skip already-compressed binary media formats: zstd adds CPU/RAM cost with no gain.
                None if is_already_compressed_media(&bytes) => report.loose_files_kept += 1,
                None => {
                    report.blobs_packed += 1;
                    report.blob_bytes_packed += size;
                    blobs.insert(name.clone(), bytes);
                    unlink.push((name.clone(), size));
                    added = true;
                }
            }
        }
        if !added && unlink.is_empty() {
            report.pack_bytes = pack_size(&blobs_dir);
            return Ok(());
        }
        if added {
            pack::write_pack(&blobs_dir, &blobs, self.opts.fsync)?;
        }
        // The pack in place now must hold every file about to go, byte for byte.
        let mut check = pack::Pack::open(&slot.dir)?.ok_or_else(|| {
            std::io::Error::other("the blob pack is missing after it was written")
        })?;
        let held = check.read_all()?;
        for (name, _) in &unlink {
            if held.get(name) != blobs.get(name) {
                return Err(std::io::Error::other(format!(
                    "the blob pack does not hold {name} as written; nothing was removed"
                ))
                .into());
            }
        }
        drop(held);
        if self.faults().stop_pack_before_unlink {
            report.pack_bytes = pack_size(&blobs_dir);
            return Ok(());
        }
        for (name, size) in &unlink {
            match fs::remove_file(blobs_dir.join(name)) {
                Ok(()) => {
                    report.loose_files_removed += 1;
                    report.loose_bytes_removed += size;
                }
                // Removed meanwhile by a person: the pack holds it either way.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        if self.opts.fsync && !unlink.is_empty() {
            sync_dir(&blobs_dir)?;
        }
        report.pack_bytes = pack_size(&blobs_dir);
        Ok(())
    }

    /// Every blob reference in the thread's history: the `blob` of each `item.completed` line,
    /// and every other object whose `path` names a file in `blobs/` (attachments and anything
    /// else), read from the sealed segments and the hot file.
    fn blob_refs(&self, slot: &Slot) -> Result<BlobRefs> {
        let mut refs = BlobRefs::default();
        let id = slot.id.to_string();
        let corrupt = |detail: String| StoreError::CorruptLog {
            thread: id.clone(),
            detail,
        };
        let file = self.open_log_read(&slot.log_path())?;
        let (hot_first, header_end, _) = self.hot_lines_in(&file, &slot.id, None)?;
        for seg in self.segments_for_read(slot, hot_first)? {
            segment::for_each_line_bounded(
                &seg,
                Some(MAX_RECOVERY_LINE_BYTES),
                segment_read_decompressed_cap(seg.first, seg.last),
                corrupt,
                |raw| {
                    refs.note(raw).map_err(|e| corrupt(e.to_string()))?;
                    Ok(true)
                },
            )?;
        }
        let len = file.metadata()?.len();
        log::scan_forward(&file, header_end, len, |_, raw| -> Result<bool> {
            refs.note(raw).map_err(|e| corrupt(e.to_string()))?;
            Ok(true)
        })?;
        Ok(refs)
    }
}

/// The fields of an `item.completed` line that name a blob.
const ITEM_BLOB_KEYS: [&str; 2] = ["blob", "fullItem"];

/// Blob references found in a thread's lines, by file name inside `blobs/`.
#[derive(Default)]
pub(super) struct BlobRefs {
    /// `item.completed` blobs and their recorded size (None when two lines disagree).
    items: BTreeMap<String, Option<u64>>,
    /// Names any other reference points at.
    other: HashSet<String>,
}

impl BlobRefs {
    /// Every name found.
    pub(super) fn names(&self) -> std::collections::BTreeSet<String> {
        self.items.keys().chain(&self.other).cloned().collect()
    }

    pub(super) fn note(&mut self, raw: &[u8]) -> serde_json::Result<()> {
        let value: Value = serde_json::from_slice(raw)?;
        let item_line = value.get("type").and_then(Value::as_str) == Some("item.completed");
        for blob in ITEM_BLOB_KEYS.iter().filter_map(|key| value.get(key)) {
            if !item_line {
                break;
            }
            match blob_name(blob) {
                Some(name) => {
                    let size = blob.get("sizeBytes").and_then(Value::as_u64);
                    let slot = self.items.entry(name).or_insert(size);
                    if *slot != size {
                        *slot = None;
                    }
                }
                None => self.walk(blob),
            }
        }
        match &value {
            Value::Object(map) => {
                for (key, v) in map {
                    if !(item_line && ITEM_BLOB_KEYS.contains(&key.as_str())) {
                        self.walk(v);
                    }
                }
            }
            other => self.walk(other),
        }
        Ok(())
    }

    fn walk(&mut self, value: &Value) {
        match value {
            Value::Object(map) => {
                if let Some(name) = blob_name(value) {
                    self.other.insert(name);
                }
                for v in map.values() {
                    self.walk(v);
                }
            }
            Value::Array(items) => items.iter().for_each(|v| self.walk(v)),
            _ => {}
        }
    }
}

/// The file name of an object whose `path` is `blobs/<name>`.
fn blob_name(value: &Value) -> Option<String> {
    value
        .get("path")?
        .as_str()?
        .strip_prefix("blobs/")
        .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\'))
        .map(str::to_owned)
}

/// Legacy thread asset files saved with a `.txt` suffix by older hosts (`asset-png-*.txt`, etc.).
fn is_legacy_binary_asset_txt(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("asset-")
        .and_then(|s| s.strip_suffix(".txt"))
    else {
        return false;
    };
    let Some((ext, _)) = rest.split_once('-') else {
        return false;
    };
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "bmp"
            | "ico"
            | "heic"
            | "heif"
            | "tiff"
            | "apng"
            | "mp4"
            | "webm"
            | "mov"
            | "ogv"
            | "mkv"
            | "avi"
            | "mp3"
            | "wav"
            | "ogg"
            | "m4a"
            | "weba"
            | "flac"
            | "aac"
            | "opus"
            | "bin"
    )
}

/// Magic-byte check for already-compressed image/video formats that should stay loose rather than
/// waste CPU/RAM being packed into zstd.
fn is_already_compressed_media(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3])
    {
        return true;
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return true;
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if (12..=4096).contains(&box_size) && (box_size as usize) <= bytes.len() {
            return matches!(
                &bytes[8..12],
                b"avif"
                    | b"avis"
                    | b"heic"
                    | b"heix"
                    | b"hevc"
                    | b"hevx"
                    | b"mif1"
                    | b"msf1"
                    | b"heif"
                    | b"qt  "
                    | b"isom"
                    | b"iso2"
                    | b"mp41"
                    | b"mp42"
                    | b"M4V "
                    | b"M4A "
                    | b"M4B "
            );
        }
    }
    false
}

/// Plain `.txt` files in `blobs/` (links, folders and dot files left out), with their sizes,
/// plus the count of legacy binary `asset-<media>-*.txt` files skipped without scanning the log.
fn loose_text_blobs(blobs_dir: &Path) -> Result<(BTreeMap<String, u64>, u64)> {
    let mut out = BTreeMap::new();
    let mut skipped_legacy = 0u64;
    for entry in fs::read_dir(blobs_dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !name.ends_with(".txt") {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        if !meta.is_file() {
            continue;
        }
        if is_legacy_binary_asset_txt(&name) {
            skipped_legacy += 1;
            continue;
        }
        out.insert(name, meta.len());
    }
    Ok((out, skipped_legacy))
}

fn pack_size(blobs_dir: &Path) -> u64 {
    fs::symlink_metadata(blobs_dir.join(pack::PACK_FILE))
        .map(|m| m.len())
        .unwrap_or(0)
}

/// Bytes of `goat.jsonl` and its sealed segments.
fn log_bytes(dir: &Path) -> Result<u64> {
    let mut total = fs::metadata(dir.join(LOG_FILE))?.len();
    for seg in segment::list(dir, false)? {
        total += fs::metadata(&seg.path)?.len();
    }
    Ok(total)
}

/// Why the thread is not cold now, if it is not.
fn cold_refusal(slot: &Slot, policy: &ColdPolicy, now: time::OffsetDateTime) -> Option<String> {
    if slot.compacting {
        return Some("a compaction of the thread is running".into());
    }
    if slot.fold.active_run_id.is_some() {
        return Some("a run is active".into());
    }
    if !slot.fold.pending_steers.is_empty() || !slot.fold.starting_input_ids.is_empty() {
        return Some("an input is being delivered".into());
    }
    idle_reason(&slot.card, policy, now)
}

/// Why the card is not idle long enough, if it is not.
fn idle_reason(
    card: &ThreadCard,
    policy: &ColdPolicy,
    now: time::OffsetDateTime,
) -> Option<String> {
    if card.active_run_id.is_some() {
        return Some("a run is active".into());
    }
    let wait = if card.archived_at.is_some() {
        policy.archived_min_idle
    } else {
        policy.min_idle
    };
    if wait.is_zero() {
        return None;
    }
    let Ok(changed) = time::OffsetDateTime::parse(
        &card.updated_at,
        &time::format_description::well_known::Rfc3339,
    ) else {
        return Some("the card has no readable change time".into());
    };
    let idle = now - changed;
    if idle < time::Duration::try_from(wait).unwrap_or(time::Duration::MAX) {
        return Some("the thread changed recently".into());
    }
    None
}
