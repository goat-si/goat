//! Startup recovery: hot lines, segment recovery, folder replay and rebuild, tail checks and refolds.

use super::*;

type RepoIdentityTuple = (Option<String>, Option<String>, Option<CardCheckout>);

fn has_repository_identity(card: &ThreadCard) -> bool {
    card.repository_key.is_some() || card.root_commit_sha.is_some() || card.checkout.is_some()
}

fn take_repository_identity(card: &ThreadCard) -> RepoIdentityTuple {
    (
        card.repository_key.clone(),
        card.root_commit_sha.clone(),
        card.checkout.clone(),
    )
}

fn set_repository_identity(card: &mut ThreadCard, identity: RepoIdentityTuple) {
    card.repository_key = identity.0;
    card.root_commit_sha = identity.1;
    card.checkout = identity.2;
}

/// Preserves persisted repository identity (`repository_key`, `root_commit_sha`, `checkout`) as one
/// atomic generation when a newer or equal-seq cached card holds non-log repository metadata that
/// an older replay or checkpoint must not overwrite, never mixing fields across generations.
fn reconcile_repository_identity(
    target: &mut ThreadCard,
    target_identity_seq: u64,
    cached: RepoIdentityTuple,
    cached_seq: u64,
) {
    let cached_present = cached.0.is_some() || cached.1.is_some() || cached.2.is_some();
    if !cached_present {
        return;
    }
    if !has_repository_identity(target) || cached_seq >= target_identity_seq {
        set_repository_identity(target, cached);
    }
}

impl Store {
    /// Seq of the first line of `goat.jsonl` (1 until the log is compacted), the end of its header,
    /// and the start offset of the line with seq `find`, if asked for and present.
    pub(super) fn hot_lines(
        &self,
        dir: &Path,
        id: &ThreadId,
        find: Option<u64>,
    ) -> Result<(u64, u64, Option<u64>)> {
        let file = self.open_log_read(&dir.join(LOG_FILE))?;
        self.hot_lines_in(&file, id, find)
    }

    /// [Self::hot_lines] on a handle the caller already holds (and checked).
    pub(super) fn hot_lines_in(
        &self,
        file: &File,
        id: &ThreadId,
        find: Option<u64>,
    ) -> Result<(u64, u64, Option<u64>)> {
        let len = file.metadata()?.len();
        let (_, header_end) = log::read_header(file, len).map_err(|e| tail_error(id, e))?;
        let mut first = None;
        let mut found = None;
        log::scan_forward(file, header_end, len, |start, raw| -> Result<bool> {
            let seq = line::decode(raw)
                .map_err(|detail| StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail,
                })?
                .seq();
            first.get_or_insert(seq);
            if find == Some(seq) {
                found = Some(start);
            }
            Ok(find.is_some_and(|f| seq < f))
        })?;
        let first = first.ok_or_else(|| StoreError::CorruptLog {
            thread: id.to_string(),
            detail: "goat.jsonl has no lines".into(),
        })?;
        Ok((first, header_end, found))
    }

    /// Check the sealed segments of a compacted thread against `goat.jsonl` and finish an
    /// interrupted compaction (segment renamed, hot file not yet swapped) by doing the swap.
    /// Segments that do not tile the history exactly are CorruptLog; nothing is deleted then.
    ///
    /// It runs before the tail check, so it takes its own first checked baseline (H): one handle,
    /// opened once, whose identity is read and compared with `expected` before the layout, the cut
    /// or the checkpoint is read from it; nothing else opens the path. Returns the identity the next
    /// step must match, and what a read-only store left unfinished.
    pub(super) fn recover_segments(
        &self,
        dir: &Path,
        id: &ThreadId,
        expected: Option<FileId>,
    ) -> Result<(Option<FileId>, Option<String>)> {
        let path = dir.join(LOG_FILE);
        // No goat.jsonl at all: tail verification reports the missing log as before.
        if self.probe(&path)?.is_none() {
            return Ok((expected, None));
        }
        let writable = self.read_only.is_none();
        let segments = segment::list(dir, writable)?;
        let corrupt = |detail: String| StoreError::CorruptLog {
            thread: id.to_string(),
            detail,
        };
        let file = self.open_log_read(&path)?;
        // Fail closed (review R1 P1-3): see [Self::verify_tail_checked].
        let identity = if writable {
            match self.handle_identity(&file, &path) {
                Some(identity) => Some(identity),
                None => return Err(self.identity_refusal(id, dir)),
            }
        } else {
            None
        };
        if let (Some(before), Some(now)) = (expected, identity)
            && before != now
        {
            return Err(corrupt(REPLACED_OUTSIDE.into()));
        }
        let baseline = identity.or(expected);
        let (hot_first, _, _) = self.hot_lines_in(&file, id, None)?;
        match segment::check(segments, hot_first).map_err(corrupt)? {
            segment::Layout::Tiled(_) => Ok((baseline, None)),
            segment::Layout::Interrupted { pending, .. } => {
                let cut_seq = pending.last + 1;
                let (_, header_end, cut) = self.hot_lines_in(&file, id, Some(cut_seq))?;
                let Some(cut) = cut else {
                    return Err(corrupt(format!(
                        "segment {}-{} has no line at seq {cut_seq} to continue from",
                        pending.first, pending.last
                    )));
                };
                let mut is_checkpoint = false;
                log::scan_forward(
                    &file,
                    cut,
                    file.metadata()?.len(),
                    |_, raw| -> Result<bool> {
                        is_checkpoint = matches!(
                            line::decode(raw),
                            Ok(Parsed::Event(ref line)) if matches!(line.event, LogEvent::Checkpoint(_))
                        ) && line::checkpoint_is_complete(raw);
                        Ok(false)
                    },
                )?;
                if !is_checkpoint {
                    return Err(corrupt(format!(
                        "seq {cut_seq} after segment {}-{} is not a complete checkpoint",
                        pending.first, pending.last
                    )));
                }
                if !writable {
                    return Ok((
                        baseline,
                        Some(format!(
                            "interrupted compaction at seq {cut_seq} not finished: the data folder is read-only"
                        )),
                    ));
                }
                let Some(src_id) = identity else {
                    return Err(self.identity_refusal(id, dir));
                };
                let (_, new_id) =
                    self.rewrite_hot_checked(id, dir, file, src_id, header_end, cut)?;
                Ok((Some(new_id), None))
            }
        }
    }

    /// Read a whole log and fold it: from `thread.created` at seq 1, or from the complete checkpoint a
    /// compacted log starts with. `Ok(None)` when it starts with neither.
    ///
    /// The segments step, the tail check and the fold use one chain of checked handles: the tail
    /// is verified (and repaired) on a handle compared with the segments step's baseline (or
    /// `expected`), and the fold reads that same handle.
    pub(super) fn replay_folder(
        &self,
        id: &ThreadId,
        expected: Option<FileId>,
    ) -> Result<Option<Replayed>> {
        let dir = self.thread_dir(id);
        let (baseline, segments_note) = self.recover_segments(&dir, id, expected)?;
        let path = dir.join(LOG_FILE);
        self.logs_opened
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.faults().fail_log_reads {
            return Err(StoreError::Io(injected("log read")));
        }
        // Repair an incomplete tail first so a torn last write does not hide the thread.
        let checked = self.verify_tail_checked(id, &path, baseline)?;
        let file = &checked.file;
        let len = checked.tail.len;
        let (header, header_end) = log::read_header(file, len).map_err(|e| tail_error(id, e))?;
        let mut state: Option<(ThreadCard, Fold)> = None;
        let mut identity_checkpoint_seq: u64 = 0;
        let mut health = Health::Ready;
        // A compacted log starts with the checkpoint it was cut at instead of seq 1.
        let mut expected: Option<u64> = None;
        log::scan_forward(file, header_end, len, |_, bytes| -> Result<bool> {
            if bytes.is_empty() || bytes.iter().all(|&b| b == 0) {
                // verify_tail already cut a trailing incomplete fragment, so this line is interior.
                return Err(StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail: format!(
                        "empty or zero-filled line where seq {} should be",
                        expected.unwrap_or(1)
                    ),
                });
            }
            let parsed = line::decode(bytes).map_err(|detail| StoreError::CorruptLog {
                thread: id.to_string(),
                detail,
            })?;
            if let Some(expected) = expected
                && parsed.seq() != expected
            {
                return Err(StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail: format!("expected seq {expected}, found {}", parsed.seq()),
                });
            }
            expected = Some(parsed.seq() + 1);
            match (parsed, &mut state) {
                (Parsed::Event(line), None) => match &line.event {
                    LogEvent::Checkpoint(cp) if line::checkpoint_is_complete(bytes) => {
                        // A checkpoint from an older build can lack a derived count.
                        let (mut card, fold) = (cp.card.clone(), cp.fold.clone());
                        strip_wire_only(&mut card);
                        if has_repository_identity(&card) {
                            identity_checkpoint_seq = line.seq;
                        }
                        fold::refresh_counts(&mut card, &fold);
                        state = Some((card, fold));
                        Ok(true)
                    }
                    LogEvent::ThreadCreated(created) if line.seq == 1 => {
                        state = Some(fold::initial(
                            id,
                            created,
                            &header.epoch,
                            line.seq,
                            &line.at,
                        ));
                        Ok(true)
                    }
                    _ => Ok(false),
                },
                (Parsed::Event(line), Some((card, f))) => {
                    fold::apply(card, f, &line);
                    Ok(true)
                }
                (Parsed::Skip { seq, .. }, Some((card, _))) => {
                    card.applied_seq = seq;
                    Ok(true)
                }
                (Parsed::Unsupported { seq, v, kind }, Some(_)) => {
                    health = Health::Unsupported { seq, v, kind };
                    Ok(false)
                }
                (_, None) => Ok(false),
            }
        })?;
        let untouched = segments_note.or_else(|| checked.tail.pending.as_ref().map(pending_text));
        let identity = checked.identity.or(baseline);
        Ok(state.map(|(card, fold)| Replayed {
            card,
            fold,
            health,
            identity_checkpoint_seq,
            identity,
            untouched,
            tail: checked.tail,
        }))
    }

    /// Rebuild the card index from the folders. Returns whether every folder was indexed; only then
    /// is the completion marker written with the rows, so an interrupted or partial rebuild is
    /// redone at the next start. I/O errors fail `open`; corrupt folders are kept and reported.
    pub(super) fn rebuild_from_folders(&self, report: &mut StartupReport) -> Result<bool> {
        let mut complete = true;
        let mut built: Vec<ThreadId> = Vec::new();
        let mut entries = self.thread_entries()?;
        entries.sort_by_key(|e| e.file_name());
        // Leftover trash means a delete renamed a folder; make those renames durable before the
        // contents go, so a power loss cannot bring back an emptied folder.
        let has_trash = entries.iter().any(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(".trash-"))
        });
        if has_trash && self.opts.fsync && self.read_only.is_none() {
            if self.faults().fail_delete_dir_sync {
                return Err(StoreError::Io(injected("threads directory sync")));
            }
            sync_dir(&self.threads_dir())?;
        }
        for entry in entries {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(".trash-") || name.starts_with(".restore-staging-") {
                if self.read_only.is_none() {
                    let _ = fs::remove_dir_all(entry.path());
                }
                continue;
            }
            if name.starts_with('.')
                || !entry.file_type()?.is_dir()
                || validate_thread_id(name).is_err()
            {
                continue;
            }
            let id = ThreadId::new(name);
            if self.index_folder(&entry.path(), &id, report)? {
                built.push(id);
            } else {
                complete = false;
            }
        }
        let writes = self.index_rows(&built)?;
        if self.faults().stop_rebuild_before_rows {
            return Err(StoreError::Io(injected("rebuild stopped before rows")));
        }
        let refs: Vec<(&ThreadCard, bool, bool, String)> = writes
            .iter()
            .map(|(c, active, doc)| (c, *active, *active, doc.clone()))
            .collect();
        lock(&self.shared).index.finish_rebuild(&refs, complete)?;
        self.index_complete
            .store(complete, std::sync::atomic::Ordering::Relaxed);
        Ok(complete)
    }

    /// A complete index can still miss a thread folder: this store writes a folder's row before
    /// the folder, so only something else put it in `threads/` (an importer, a restore from a
    /// backup, a copy from another data folder). Index each such folder that holds a log (#5518).
    /// With nothing missing this costs one listing of `threads/` and no log is opened. A folder that
    /// cannot be indexed, an I/O error included, is reported in `unindexed` and marks the index
    /// incomplete, as a rebuild would; the next start tries it again. Such a folder never stops the
    /// start. `indexed` holds the id of every index row, loaded or not: a folder whose row did not
    /// load (reported corrupt or left) belongs to that row and is not looked at again here.
    pub(super) fn index_missing_folders(
        &self,
        indexed: &HashSet<String>,
        report: &mut StartupReport,
    ) -> Result<()> {
        if self.read_only.is_some() {
            return Ok(());
        }
        let mut missing: Vec<(ThreadId, PathBuf)> = {
            let entries = self.thread_entries()?;
            let slots = self.slots.read().unwrap_or_else(|p| p.into_inner());
            entries
                .iter()
                .filter_map(|entry| {
                    let name = entry.file_name();
                    let name = name.to_str()?;
                    if name.starts_with('.')
                        || validate_thread_id(name).is_err()
                        || indexed.contains(name)
                    {
                        return None;
                    }
                    let id = ThreadId::new(name);
                    (!slots.contains_key(&id)).then(|| (id, entry.path()))
                })
                .collect()
        };
        if missing.is_empty() {
            return Ok(());
        }
        missing.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        let mut built: Vec<ThreadId> = Vec::new();
        let mut complete = true;
        for (id, dir) in missing {
            match self.index_added_folder(&id, &dir, report) {
                Ok(Some(true)) => built.push(id),
                Ok(Some(false)) => complete = false,
                Ok(None) => {}
                // A folder this store did not write may not be readable (permissions, a file
                // in use): it stays out of the index and is reported, like a corrupt one.
                Err(StoreError::Io(e)) => {
                    report.unindexed.push(Problem {
                        thread_id: id.to_string(),
                        detail: format!("i/o error ({:?})", e.kind()),
                    });
                    complete = false;
                }
                Err(e) => return Err(e),
            }
        }
        if !built.is_empty() {
            let writes = self.index_rows(&built)?;
            let refs: Vec<(&ThreadCard, bool, bool, String)> = writes
                .iter()
                .map(|(c, active, doc)| (c, *active, *active, doc.clone()))
                .collect();
            lock(&self.shared).index.upsert_durable(&refs)?;
            report
                .discovered
                .extend(built.iter().map(|id| id.to_string()));
        }
        if !complete {
            self.index_complete
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }

    /// [Self::index_folder] for a folder [Self::index_missing_folders] found; `None` when it is
    /// not a thread. Only a real folder with a log is a thread: a link, a file or a folder without
    /// goat.jsonl stays as it is. A restore intent is reconciled by its own step first.
    fn index_added_folder(
        &self,
        id: &ThreadId,
        dir: &Path,
        report: &mut StartupReport,
    ) -> Result<Option<bool>> {
        if !self.probe(dir)?.is_some_and(|meta| meta.is_dir())
            || !self
                .probe(&dir.join(LOG_FILE))?
                .is_some_and(|meta| meta.is_file())
            || self.probe(&self.restore_intent_path(id))?.is_some()
        {
            return Ok(None);
        }
        self.index_folder(dir, id, report).map(Some)
    }

    /// Index one thread folder for [Self::rebuild_from_folders] and [Self::index_missing_folders]:
    /// check its log's tail, take its card from card.json (when it matches the log) or a replay,
    /// sync the tail and install its slot. False, with the folder reported in `unindexed`, when
    /// the folder cannot be indexed; I/O errors fail.
    fn index_folder(&self, dir: &Path, id: &ThreadId, report: &mut StartupReport) -> Result<bool> {
        let unindexed = |report: &mut StartupReport, detail: String| {
            report.unindexed.push(Problem {
                thread_id: id.to_string(),
                detail,
            });
            Ok(false)
        };
        if self.faults().fail_log_reads {
            return Err(StoreError::Io(injected("log read")));
        }
        self.logs_opened
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The segments step takes the first checked baseline; the tail is verified on a handle
        // compared with it. A refusal (identity unavailable) leaves the folder unindexed and
        // untouched; the next start tries again.
        let (baseline, segments_note) = match self.recover_segments(dir, id, None) {
            Ok(found) => found,
            Err(StoreError::CorruptLog { detail, .. }) => return unindexed(report, detail),
            Err(e) => return Err(e),
        };
        let checked = match self.verify_tail_checked(id, &dir.join(LOG_FILE), baseline) {
            Ok(checked) => checked,
            Err(StoreError::CorruptLog { detail, .. }) => return unindexed(report, detail),
            Err(e) => return Err(e),
        };
        if let Some(note) =
            segments_note.or_else(|| checked.tail.pending.as_ref().map(pending_text))
        {
            report.untouched.push(Problem {
                thread_id: id.to_string(),
                detail: note,
            });
        }
        let identity = checked.identity.or(baseline);
        let tail = checked.tail;
        drop(checked.file);
        if let Some(repair) = &tail.repair {
            report.repaired.push(Repaired {
                thread_id: id.to_string(),
                repair: repair_text(repair),
            });
        }
        let cached = read_card_file(dir)?.filter(|f| {
            f.card.id == *id && f.card.epoch == tail.epoch && f.card.applied_seq <= tail.last_seq()
        });
        let mut slot = match cached {
            Some(file) => {
                let mut slot = self.new_slot(id.clone(), file.card, file.fold, Health::Unverified);
                slot.log_file_id = identity;
                fold::refresh_counts(&mut slot.card, &slot.fold);
                match self.apply_tail(&mut slot, &tail) {
                    Ok(()) => slot,
                    Err(StoreError::CorruptLog { detail, .. }) => return unindexed(report, detail),
                    Err(e) => return Err(e),
                }
            }
            None => match self.replay_folder(id, identity) {
                Ok(Some(replayed)) => {
                    report.refolded.push(id.to_string());
                    let mut slot =
                        self.new_slot(id.clone(), replayed.card, replayed.fold, replayed.health);
                    slot.header_end = tail.header_end;
                    slot.len = tail.len;
                    slot.synced_len = 0;
                    slot.log_file_id = replayed.identity;
                    slot
                }
                Ok(None) => return unindexed(report, "no thread.created line".into()),
                Err(StoreError::CorruptLog { detail, .. }) => return unindexed(report, detail),
                Err(e) => return Err(e),
            },
        };
        // The tail seen here may not be durable yet: sync it before its row is stored.
        self.sync_log(&mut slot)?;
        self.insert_slot(slot);
        Ok(true)
    }

    /// The index rows of freshly indexed threads: card, whether it needs a startup check, doc.
    fn index_rows(&self, ids: &[ThreadId]) -> Result<Vec<(ThreadCard, bool, String)>> {
        let entries: Vec<Arc<Mutex<Slot>>> = {
            let slots = self.slots.read().unwrap_or_else(|p| p.into_inner());
            ids.iter().filter_map(|id| slots.get(id).cloned()).collect()
        };
        let mut writes = Vec::with_capacity(entries.len());
        for slot in &entries {
            let slot = lock(slot);
            let active = needs_startup_check(&slot.fold, &slot.card);
            writes.push((
                slot.card.clone(),
                active,
                index_doc(&slot.card, &slot.fold)?,
            ));
        }
        Ok(writes)
    }

    /// Startup recovery for a row marked dirty / creating / active.
    pub(super) fn recover_startup(&self, id: &ThreadId, report: &mut StartupReport) -> Result<()> {
        let Some(slot) = self.slot(id) else {
            return Ok(());
        };
        let mut slot = lock(&slot);
        if self.probe(&slot.dir)?.is_none() {
            // Deleted (row marked dirty before the folder moved to trash) or never created.
            if self.read_only.is_some() {
                report.leave(id, "unfinished delete kept: the data folder is read-only");
                return Ok(());
            }
            drop(slot);
            self.slots
                .write()
                .unwrap_or_else(|p| p.into_inner())
                .remove(id);
            lock(&self.shared).forget(id);
            self.finish_missing_folder_delete(id)?;
            report.removed_deleted.push(id.to_string());
            return Ok(());
        }
        // Prefer card.json when it is newer than the index row; at the same applied_seq, adopt any
        // persisted repository identity metadata missing from the index row.
        if let Some(file) = read_card_file(&slot.dir)?
            && file.card.id == *id
            && file.card.epoch == slot.card.epoch
        {
            if file.card.applied_seq > slot.card.applied_seq {
                let slot = &mut *slot;
                let prev_seq = slot.card.applied_seq;
                let prev_identity = take_repository_identity(&slot.card);
                let card_seq = slot.card.card_seq;
                let file_seq = file.card.applied_seq;
                slot.card = file.card;
                strip_wire_only(&mut slot.card);
                reconcile_repository_identity(&mut slot.card, file_seq, prev_identity, prev_seq);
                slot.card.card_seq = card_seq;
                slot.fold = file.fold;
                slot.native_loaded = true;
                fold::refresh_counts(&mut slot.card, &slot.fold);
                if !slot.recorded_boot_bound {
                    slot.boot_applied_seq = slot.card.applied_seq;
                }
            } else if file.card.applied_seq == slot.card.applied_seq
                && has_repository_identity(&file.card)
            {
                // `card.json` is written before the SQLite index row, so at equal `applied_seq`
                // adopt `card.json`'s whole repository-identity generation atomically.
                set_repository_identity(&mut slot.card, take_repository_identity(&file.card));
            }
        }
        let before = slot.card.applied_seq;
        match self.verify_and_refold(&mut slot, report) {
            Ok(()) => {
                if slot.card.applied_seq != before {
                    report.refolded.push(id.to_string());
                }
                if let Health::Unsupported { seq, v, kind } = &slot.health {
                    report.unsupported.push(Problem {
                        thread_id: id.to_string(),
                        detail: format!("line {seq}: type {kind:?} v {v}"),
                    });
                }
                if needs_startup_check(&slot.fold, &slot.card)
                    && matches!(slot.health, Health::Ready)
                {
                    // Settlement appends and persists this thread right after recovery.
                    slot.stale = true;
                } else {
                    self.persist(&mut slot)?;
                }
            }
            // Refused by the write gate (a repair on a log whose identity could not be read):
            // nothing was written and nothing is known to be wrong; the thread stays unverified.
            Err(e) if is_refusal(&e) => {
                slot.health = Health::Unverified;
                report.leave(id, refusal_detail(&e));
            }
            Err(StoreError::CorruptLog { detail, .. }) => {
                slot.health = Health::Corrupt(detail.clone());
                report.corrupt.push(Problem {
                    thread_id: id.to_string(),
                    detail,
                });
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// Verify the log tail (repairing an incomplete tail) and fold lines after `appliedSeq`.
    pub(super) fn verify_and_refold(
        &self,
        slot: &mut Slot,
        report: &mut StartupReport,
    ) -> Result<()> {
        self.logs_opened
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.faults().fail_log_reads {
            return Err(StoreError::Io(injected("log read")));
        }
        let dir = slot.dir.clone();
        // The segments step takes the first checked baseline (compared with the identity this run
        // recorded, if any); the tail is verified on a handle compared with it.
        let (baseline, segments_note) = self.recover_segments(&dir, &slot.id, slot.log_file_id)?;
        if self.faults().fail_tail_check {
            return Err(StoreError::Io(injected("tail check")));
        }
        self.restore_native(slot)?;
        let checked = self.verify_tail_checked(&slot.id, &slot.log_path(), baseline)?;
        if let Some(note) =
            segments_note.or_else(|| checked.tail.pending.as_ref().map(pending_text))
        {
            report.leave(&slot.id, note);
        }
        // From here on in this run the thread's identity is the one this check read; it never
        // goes back to None (after a restart the first checked file is trusted: lane doc,
        // "Offline replacement").
        if let Some(identity) = checked.identity.or(baseline) {
            slot.log_file_id = Some(identity);
        }
        let tail = checked.tail;
        drop(checked.file);
        if let Some(repair) = &tail.repair {
            report.repaired.push(Repaired {
                thread_id: slot.id.to_string(),
                repair: repair_text(repair),
            });
        }
        self.apply_tail(slot, &tail)
    }

    /// Put back the native agent history the index doc leaves out, from card.json when it holds
    /// exactly the row's state. Otherwise `apply_tail` replays the log (rare: card.json is written
    /// before the row, so it only lags after outside damage).
    pub(super) fn restore_native(&self, slot: &mut Slot) -> Result<()> {
        if slot.native_loaded {
            return Ok(());
        }
        if let Some(file) = read_card_file(&slot.dir)?
            && file.card.id == slot.id
            && file.card.epoch == slot.card.epoch
            && file.card.applied_seq == slot.card.applied_seq
        {
            slot.fold.native_agents = file.fold.native_agents;
            slot.fold.native_agents_truncated = file.fold.native_agents_truncated;
            slot.fold.native_agents_from = file.fold.native_agents_from;
            slot.native_loaded = true;
        }
        Ok(())
    }

    pub(super) fn apply_tail(&self, slot: &mut Slot, tail: &Tail) -> Result<()> {
        slot.header_end = tail.header_end;
        slot.len = tail.len;
        // What was read may not be durable yet (written by a process that crashed before syncing).
        slot.synced_len = if self.opts.fsync { 0 } else { tail.len };
        let last_seq = tail.last_seq();
        if tail.epoch != slot.card.epoch || last_seq < slot.card.applied_seq || !slot.native_loaded
        {
            // The cache does not belong to this log, or its native agent history is not at hand:
            // replay the whole log.
            match self.replay_folder(&slot.id, slot.log_file_id)? {
                Some(mut replayed) => {
                    if replayed.card.epoch == slot.card.epoch
                        && replayed.card.applied_seq >= slot.card.applied_seq
                    {
                        if slot.card.has_delivered_conversation == Some(true) {
                            replayed.card.has_delivered_conversation = Some(true);
                        }
                        reconcile_repository_identity(
                            &mut replayed.card,
                            replayed.identity_checkpoint_seq,
                            take_repository_identity(&slot.card),
                            slot.card.applied_seq,
                        );
                    }
                    let card_seq = slot.card.card_seq;
                    slot.card = replayed.card;
                    slot.card.card_seq = card_seq;
                    slot.fold = replayed.fold;
                    slot.health = replayed.health;
                    slot.native_loaded = true;
                    if !slot.recorded_boot_bound {
                        slot.boot_applied_seq = slot.card.applied_seq;
                    }
                    if let Some(identity) = replayed.identity {
                        slot.log_file_id = Some(identity);
                    }
                    return Ok(());
                }
                None => {
                    return Err(StoreError::CorruptLog {
                        thread: slot.id.to_string(),
                        detail: "no thread.created line".into(),
                    });
                }
            }
        }
        if last_seq > slot.card.applied_seq {
            self.fold_after(slot)?;
        } else {
            slot.health = Health::Ready;
        }
        Ok(())
    }

    /// Fold the lines after `appliedSeq` (read backwards from the end, applied in order).
    pub(super) fn fold_after(&self, slot: &mut Slot) -> Result<()> {
        // A new handle on the path: it must be the file this run checked.
        let path = slot.log_path();
        let file = self.open_log_read(&path)?;
        if self.read_only.is_none() {
            // Fail closed (review R1 P1-3): the handle must be the file this run checked.
            match (slot.log_file_id, self.handle_identity(&file, &path)) {
                (Some(before), Some(now)) if before == now => {}
                (Some(_), Some(_)) => {
                    return Err(StoreError::CorruptLog {
                        thread: slot.id.to_string(),
                        detail: REPLACED_OUTSIDE.into(),
                    });
                }
                _ => return Err(self.identity_refusal(&slot.id, &slot.dir)),
            }
        }
        let mut after = slot.card.applied_seq;
        let mut lines: Vec<(Parsed, bool)> = Vec::new();
        let id = slot.id.to_string();
        log::scan_back(
            &file,
            slot.header_end,
            slot.len,
            |_, bytes| -> Result<bool> {
                let parsed = line::decode(bytes).map_err(|detail| StoreError::CorruptLog {
                    thread: id.clone(),
                    detail,
                })?;
                if parsed.seq() <= after {
                    return Ok(false);
                }
                let complete_checkpoint = matches!(
                    &parsed,
                    Parsed::Event(line) if matches!(line.event, LogEvent::Checkpoint(_))
                ) && line::checkpoint_is_complete(bytes);
                lines.push((parsed, complete_checkpoint));
                Ok(true)
            },
        )?;
        lines.reverse();
        slot.health = Health::Ready;
        // The cache is older than the start of a compacted log: continue from the checkpoint the
        // log now starts with (it carries the whole fold).
        if let Some((first, complete)) = lines.first()
            && first.seq() > after + 1
        {
            let (Parsed::Event(line), true) = (first, *complete) else {
                return Err(StoreError::CorruptLog {
                    thread: id,
                    detail: format!(
                        "goat.jsonl starts at seq {} without a checkpoint; the cache is at {after}",
                        first.seq()
                    ),
                });
            };
            if let LogEvent::Checkpoint(cp) = &line.event {
                let card_seq = slot.card.card_seq;
                let same_epoch = slot.card.epoch == cp.card.epoch;
                let known_conversation =
                    same_epoch && slot.card.has_delivered_conversation == Some(true);
                let prev_seq = slot.card.applied_seq;
                let prev_identity = same_epoch.then(|| take_repository_identity(&slot.card));
                let cp_seq = cp.card.applied_seq;
                slot.card = cp.card.clone();
                if known_conversation {
                    slot.card.has_delivered_conversation = Some(true);
                }
                if let Some(prev_identity) = prev_identity {
                    reconcile_repository_identity(&mut slot.card, cp_seq, prev_identity, prev_seq);
                }
                strip_wire_only(&mut slot.card);
                slot.card.card_seq = card_seq;
                slot.fold = cp.fold.clone();
                fold::refresh_counts(&mut slot.card, &slot.fold);
                if !slot.recorded_boot_bound {
                    slot.boot_applied_seq = slot.card.applied_seq;
                }
                after = line.seq;
                lines.remove(0);
            }
        }
        let lines: Vec<Parsed> = lines.into_iter().map(|(parsed, _)| parsed).collect();
        for (expected, parsed) in (after + 1..).zip(lines) {
            if parsed.seq() != expected {
                return Err(StoreError::CorruptLog {
                    thread: id,
                    detail: format!("expected seq {expected}, found {}", parsed.seq()),
                });
            }
            match parsed {
                Parsed::Event(line) => fold::apply(&mut slot.card, &mut slot.fold, &line),
                Parsed::Skip { seq, .. } => slot.card.applied_seq = seq,
                Parsed::Unsupported { seq, v, kind } => {
                    slot.health = Health::Unsupported { seq, v, kind };
                    break;
                }
            }
        }
        if !slot.recorded_boot_bound {
            slot.boot_applied_seq = slot.card.applied_seq;
        }
        Ok(())
    }

    pub(super) fn slot(&self, id: &ThreadId) -> Option<Arc<Mutex<Slot>>> {
        self.slots
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned()
    }

    /// First touch in this process: verify the tail, catch up the card and settle what the last
    /// process left open, if the start could not.
    pub(super) fn ensure_ready(&self, slot: &mut Slot) -> Result<()> {
        self.make_ready(slot).map(|_| ())
    }

    /// [Self::ensure_ready], with the lines that settled the thread now.
    pub(super) fn make_ready(&self, slot: &mut Slot) -> Result<Option<Appended>> {
        // That settlement failed half way. Nobody used the thread since, so no actor is there to
        // recover it: this touch does.
        if slot.unsettled {
            self.reopen_poisoned(slot)?;
        }
        if matches!(slot.health, Health::Unverified) {
            let mut scratch = StartupReport::empty();
            let before = slot.card.applied_seq;
            let checked = self.verify_and_refold(slot, &mut scratch);
            lock(&self.later_untouched).append(&mut scratch.untouched);
            match checked {
                Ok(()) => {
                    if slot.card.applied_seq != before {
                        match self.persist(slot) {
                            Ok(()) => {}
                            // The cache cannot be written through the gate now; the next flush
                            // retries. Reading the thread does not depend on it.
                            Err(e) if is_refusal(&e) => {
                                slot.stale = true;
                                self.want_flush();
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                // A repair the write gate refused: nothing was written, the thread stays unverified
                // and the next touch tries again.
                Err(e) if is_refusal(&e) => return Err(e),
                Err(StoreError::CorruptLog { detail, .. }) => slot.health = Health::Corrupt(detail),
                Err(e) => return Err(e),
            }
        }
        slot.check_health()?;
        if !slot.unsettled {
            return Ok(None);
        }
        let settled = self.settle_left_open(slot);
        if settled.is_err() && matches!(slot.health, Health::Ready) {
            // Not readable before it is settled: a reader would miss the lines that settle it.
            slot.health = Health::Unverified;
        }
        settled
    }

    fn settle_left_open(&self, slot: &mut Slot) -> Result<Option<Appended>> {
        let events = self
            .settlement(slot, recover_thread::HOST_RESTARTED)?
            .events;
        let settled = if events.is_empty() {
            None
        } else {
            Some(self.append_locked(slot, events)?)
        };
        slot.unsettled = false;
        slot.forget_settled_cancels();
        Ok(settled)
    }
}
