//! Rewrite one thread's folder for a confirmed connector purge.
//!
//! The order makes every crash point readable. Each sealed segment is replaced under its own name,
//! oldest first, then `goat.jsonl` with the new epoch, then the blobs only removed lines used go.
//! Seqs do not change, so after each rename the segments and the hot file still tile the history.
//! Running the same purge again finishes what a crash left. See
//! docs/design/devlog/2026-12-23-google-disconnect-data-purge.md.

use std::collections::BTreeSet;

use serde_json::Value;

use super::cold::BlobRefs;
use super::*;
use crate::blob::pack;
use crate::purge_rules::{Asked, ConnectorPurge, Rules};

/// What [Store::purge_connector_data] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectorPurgeReport {
    pub lines_changed: u64,
    pub files_rewritten: u32,
    pub blobs_removed: u64,
}

/// The state a rewrite carries from file to file.
struct Rewrite<'a> {
    id: &'a ThreadId,
    rules: Rules<'a>,
    state: Option<(ThreadCard, Fold)>,
    /// Blobs the rewritten lines still name.
    kept: BlobRefs,
    changed: u64,
}

impl Rewrite<'_> {
    fn corrupt(&self, detail: impl Into<String>) -> StoreError {
        StoreError::CorruptLog {
            thread: self.id.to_string(),
            detail: detail.into(),
        }
    }

    /// The line as it is stored afterwards, without its newline. A line the purge does not change
    /// keeps its exact bytes, so nothing a newer build wrote into it is lost.
    fn line(&mut self, raw: &[u8]) -> Result<Vec<u8>> {
        let line = match line::decode(raw).map_err(|detail| self.corrupt(detail))? {
            Parsed::Event(line) => *line,
            Parsed::Unsupported { seq, v, kind } => {
                return Err(StoreError::UnsupportedEvent {
                    thread: self.id.to_string(),
                    seq,
                    kind,
                    v,
                });
            }
            // An event type this build does not know may carry removed text: it becomes a change
            // of nothing, which every build reads.
            Parsed::Skip { seq } if self.rules.purge.covers(seq) => {
                let at = serde_json::from_slice::<Value>(raw)?
                    .get("at")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| self.corrupt(format!("line {seq} has no time")))?;
                LogLine::new(seq, at, LogEvent::ThreadChanged(Box::default()))
            }
            Parsed::Skip { seq } => {
                if let Some((card, _)) = self.state.as_mut() {
                    card.applied_seq = seq;
                }
                self.kept.note(raw)?;
                return Ok(raw.to_vec());
            }
        };
        let original = line.clone();
        let mut line = line;
        self.fold(&mut line)?;
        let out = if line == original && matches!(line::decode(raw), Ok(Parsed::Event(_))) {
            raw.to_vec()
        } else {
            self.changed += 1;
            let mut bytes = line::encode(&LogLine::new(line.seq, line.at, line.event))?;
            bytes.pop();
            bytes
        };
        self.kept.note(&out)?;
        Ok(out)
    }

    /// Apply the rules to `line` and fold it, building a checkpoint again from the folded state.
    fn fold(&mut self, line: &mut LogLine) -> Result<()> {
        let purge = self.rules.purge;
        if let LogEvent::Checkpoint(cp) = &mut line.event {
            let Some((card, fold)) = self.state.take() else {
                return Err(self.corrupt("a checkpoint comes before thread.created"));
            };
            cp.card.epoch = purge.new_epoch.clone();
            if purge.start_seq.is_some_and(|start| line.seq >= start) {
                // Only what the log's events determine is replaced; facts the host wrote into the
                // card beside the log (repository, checkout) stay.
                cp.card.title = card.title;
                cp.card.title_source = card.title_source;
                cp.card.title_regeneration = card.title_regeneration;
                cp.card.last_title_regeneration = card.last_title_regeneration;
                cp.card.needs_you = card.needs_you;
                cp.card.latest_answer_excerpt = card.latest_answer_excerpt;
                cp.card.latest_run_reason = card.latest_run_reason;
                cp.card.engine_ref = card.engine_ref;
                cp.fold = fold;
            }
            purge.relink_card(&mut cp.card);
            self.state = Some((cp.card.clone(), cp.fold.clone()));
            return Ok(());
        }
        self.rules.apply(line.seq, &mut line.event);
        match (&line.event, self.state.as_mut()) {
            (LogEvent::ThreadCreated(created), None) => {
                self.state = Some(fold::initial(
                    self.id,
                    created,
                    &purge.new_epoch,
                    line.seq,
                    &line.at,
                ));
            }
            (_, Some((card, fold))) => fold::apply(card, fold, line),
            (_, None) => return Err(self.corrupt("the log does not start with thread.created")),
        }
        Ok(())
    }
}

impl Store {
    /// The files in `blobs/` that only lines this purge changes use (outputs, long texts, images and
    /// attachments of removed rows), and the questions it replaces. Nothing is changed. The caller
    /// records both before it calls [Self::purge_connector_data], because the rewritten lines no
    /// longer name them.
    pub fn prepare_connector_purge(
        &self,
        id: &ThreadId,
        purge: &ConnectorPurge,
    ) -> Result<(Vec<String>, Asked)> {
        let entry = self.held_for_purge(id)?;
        let mut slot = lock(&entry);
        self.ensure_ready(&mut slot)?;
        slot.check_health()?;
        let mut before = BlobRefs::default();
        let mut attachments = BTreeSet::new();
        let mut rewrite = Rewrite {
            id,
            rules: Rules::new(purge),
            state: None,
            kept: BlobRefs::default(),
            changed: 0,
        };
        self.each_raw_line(&slot, |raw| {
            let out = rewrite.line(raw)?;
            if out != raw {
                before.note(raw)?;
                attachment_ids(&serde_json::from_slice(raw)?, &mut attachments);
            }
            Ok(())
        })?;
        let mut names = before.names();
        for name in &names {
            if let Ok(bytes) = blob::read_blob(&slot.dir, &format!("{}/{name}", blob::BLOB_DIR))
                && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
            {
                attachment_ids(&value, &mut attachments);
            }
        }
        for name in loose_names(&slot.dir.join(blob::BLOB_DIR))? {
            let stem = name.split_once('.').map_or(name.as_str(), |(stem, _)| stem);
            if attachments.contains(stem) {
                names.insert(name);
            }
        }
        let kept = rewrite.kept.names();
        let files = names.into_iter().filter(|n| !kept.contains(n)).collect();
        Ok((files, rewrite.rules.asked))
    }

    /// Rewrite the thread's folder as `purge` says and remove `files`
    /// ([Self::prepare_connector_purge]). Refused while a run is active. Running it again with the
    /// same arguments is safe and finishes a purge that was cut short.
    pub fn purge_connector_data(
        &self,
        id: &ThreadId,
        purge: &ConnectorPurge,
        files: &[String],
    ) -> Result<ConnectorPurgeReport> {
        let entry = self.held_for_purge(id)?;
        let mut slot = lock(&entry);
        self.write_gate(&mut slot)?;
        slot.check_health()?;
        if let Some(run) = &slot.fold.active_run_id {
            return Err(StoreError::InvalidEvent(format!(
                "run {run} is active; the thread cannot be purged"
            )));
        }
        let Some(old_id) = slot.log_file_id else {
            return Err(self.identity_refusal(id, &slot.dir));
        };
        // From here a start must read the log again instead of trusting the cached card.
        lock(&self.shared)
            .index
            .mark_durable(id.as_str(), true, false)?;
        slot.durable_dirty = true;

        let mut rewrite = Rewrite {
            id,
            rules: Rules::new(purge),
            state: None,
            kept: BlobRefs::default(),
            changed: 0,
        };
        let mut report = ConnectorPurgeReport::default();
        let source = self.open_log_read(&slot.log_path())?;
        let (hot_first, header_end, _) = self.hot_lines_in(&source, id, None)?;
        for segment in self.segments_for_read(&slot, hot_first)? {
            segment::rewrite(&segment, self.opts.fsync, |out| {
                self.each_segment_line(id, &segment, |raw| {
                    out.write_all(&rewrite.line(raw)?)?;
                    Ok(out.write_all(b"\n")?)
                })
            })?;
            report.files_rewritten += 1;
            self.purge_fault(report.files_rewritten)?;
        }
        let header = {
            let mut bytes = serde_json::to_vec(&LogHeader::new(purge.new_epoch.clone()))?;
            bytes.push(b'\n');
            bytes
        };
        let source_len = source.metadata()?.len();
        #[cfg(windows)]
        slot.wait_for_log_snapshots();
        self.drop_writer(&mut slot);
        let path = slot.log_path();
        let mut new_id = None;
        let replaced = segment::replace_hot(
            &slot.dir,
            self.opts.fsync,
            |out, partial| {
                // Owned here so it closes before the rename: Windows refuses to replace a file
                // that is still open.
                let source = source;
                new_id = self.handle_identity(out.get_ref(), partial);
                if new_id.is_none() {
                    return Err(self.identity_refusal(id, &slot.dir));
                }
                out.write_all(&header)?;
                log::scan_forward(&source, header_end, source_len, |_, raw| -> Result<bool> {
                    out.write_all(&rewrite.line(raw)?)?;
                    out.write_all(b"\n")?;
                    Ok(true)
                })
            },
            || {
                let now = File::open(&path)
                    .ok()
                    .and_then(|file| self.handle_identity(&file, &path));
                if now == Some(old_id) {
                    Ok(())
                } else {
                    Err(StoreError::CorruptLog {
                        thread: id.to_string(),
                        detail: REPLACED_OUTSIDE.into(),
                    })
                }
            },
        );
        let len = match replaced {
            Ok(len) => len,
            Err((renamed, error)) => {
                if renamed {
                    slot.health = Health::Poisoned(format!("purge failed after rename: {error}"));
                    slot.swap_uncertain = true;
                    slot.subs.clear();
                }
                return Err(error);
            }
        };
        report.files_rewritten += 1;
        report.lines_changed = rewrite.changed;
        let Some((card, fold)) = rewrite.state.take() else {
            return Err(rewrite.corrupt("the log has no lines"));
        };
        self.install_purged(&mut slot, card, fold, header.len() as u64, len, new_id);
        self.purge_fault(report.files_rewritten)?;

        let kept = rewrite.kept.names();
        report.blobs_removed = self.remove_blobs(&slot.dir, files, &kept)?;
        remove_torn_tails(&slot.dir)?;
        if self.opts.fsync {
            sync_dir(&slot.dir)?;
        }
        self.persist_durable(&mut slot)?;
        // Readers of the old epoch disconnect and read the thread again.
        slot.subs.clear();
        let slot = &mut *slot;
        lock(&self.shared).put(&mut slot.card, &slot.fold, true);
        Ok(report)
    }

    /// Remove what earlier card rows left in the card index files, after threads were purged. False
    /// when the index was busy and must be scrubbed again later.
    pub fn scrub_card_index(&self) -> Result<bool> {
        let done = lock(&self.shared).index.scrub()?;
        match fs::remove_file(self.root.join(format!("{INDEX_FILE}.pre-rebuild.bak"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(done),
        }
    }

    /// The thread's slot with no compaction running or queued for it.
    fn held_for_purge(&self, id: &ThreadId) -> Result<Arc<Mutex<Slot>>> {
        self.with_thread_held(id, |_| ())?;
        self.slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))
    }

    fn install_purged(
        &self,
        slot: &mut Slot,
        mut card: ThreadCard,
        fold: Fold,
        header_end: u64,
        len: u64,
        identity: Option<FileId>,
    ) {
        strip_wire_only(&mut card);
        card.card_seq = slot.card.card_seq;
        // Facts the host keeps on the card and not in the log.
        card.repository_key = slot.card.repository_key.take();
        card.root_commit_sha = slot.card.root_commit_sha.take();
        card.checkout = slot.card.checkout.take();
        card.launched_by = slot.card.launched_by.take();
        fold::refresh_counts(&mut card, &fold);
        fold::refresh_status(&mut card, &fold);
        slot.card = card;
        slot.fold = fold;
        slot.header_end = header_end;
        slot.len = len;
        slot.synced_len = if self.opts.fsync { 0 } else { len };
        slot.log_file_id = identity;
        slot.hints.clear();
        slot.last_checkpoint = None;
        slot.hot_checkpoint_bytes = 0;
        slot.cold_seq = None;
        slot.native_loaded = true;
        slot.health = Health::Ready;
    }

    pub(super) fn each_segment_line(
        &self,
        id: &ThreadId,
        segment: &segment::Segment,
        mut each: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        segment::for_each_line_bounded(
            segment,
            Some(MAX_RECOVERY_LINE_BYTES),
            segment_read_decompressed_cap(segment.first, segment.last),
            |detail| StoreError::CorruptLog {
                thread: id.to_string(),
                detail,
            },
            |raw| each(raw).map(|()| true),
        )
    }

    pub(super) fn each_raw_line(
        &self,
        slot: &Slot,
        mut each: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let file = self.open_log_read(&slot.log_path())?;
        let (hot_first, header_end, _) = self.hot_lines_in(&file, &slot.id, None)?;
        for segment in self.segments_for_read(slot, hot_first)? {
            self.each_segment_line(&slot.id, &segment, &mut each)?;
        }
        let len = file.metadata()?.len();
        log::scan_forward(&file, header_end, len, |_, raw| each(raw).map(|()| true))
    }

    /// Remove `files` from the thread's loose blobs and its pack, except those in `kept`.
    fn remove_blobs(
        &self,
        thread_dir: &Path,
        files: &[String],
        kept: &BTreeSet<String>,
    ) -> Result<u64> {
        let dir = thread_dir.join(blob::BLOB_DIR);
        let removable: Vec<&String> = files
            .iter()
            .filter(|name| !kept.contains(*name) && blob::is_blob_name(name))
            .collect();
        let mut removed = BTreeSet::new();
        for name in &removable {
            match fs::remove_file(dir.join(name)) {
                Ok(()) => {
                    removed.insert(name.as_str());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(mut held) = pack::Pack::open(thread_dir)? {
            let mut blobs = held.read_all()?;
            let packed = blobs.len();
            for name in &removable {
                if blobs.remove(name.as_str()).is_some() {
                    removed.insert(name.as_str());
                }
            }
            if blobs.len() != packed {
                drop(held);
                pack::write_pack(&dir, &blobs, self.opts.fsync)?;
            }
        }
        if self.opts.fsync && !removed.is_empty() {
            sync_dir(&dir)?;
        }
        Ok(removed.len() as u64)
    }

    fn purge_fault(&self, files_rewritten: u32) -> Result<()> {
        if self.faults().stop_purge_after_files == Some(files_rewritten) {
            return Err(StoreError::Io(injected("connector purge")));
        }
        Ok(())
    }
}

/// Ids of attachments and images `value` names.
fn attachment_ids(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(id) = map.get("attachmentId").and_then(Value::as_str) {
                out.insert(id.to_owned());
            }
            if map.contains_key("mimeType")
                && let Some(id) = map.get("id").and_then(Value::as_str)
            {
                out.insert(id.to_owned());
            }
            map.values().for_each(|v| attachment_ids(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| attachment_ids(v, out)),
        _ => {}
    }
}

fn loose_names(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut names = Vec::new();
    for entry in entries {
        if let Ok(name) = entry?.file_name().into_string()
            && blob::is_blob_name(&name)
        {
            names.push(name);
        }
    }
    Ok(names)
}

/// Bytes a tail repair cut are kept beside the log; a purge removes them with the rest.
fn remove_torn_tails(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&format!("{LOG_FILE}.torn-")))
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
