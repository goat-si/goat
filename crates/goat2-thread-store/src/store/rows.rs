//! Startup rows and slots: index rows, restore intents, the trash sweep and committed or abandoned creates.

use super::*;

impl Store {
    /// False when the last index rebuild could not index every folder: the card list is degraded
    /// until a later start rebuilds it completely.
    pub fn index_complete(&self) -> bool {
        self.index_complete
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn new_slot(
        &self,
        id: ThreadId,
        mut card: ThreadCard,
        fold: Fold,
        health: Health,
    ) -> Slot {
        strip_wire_only(&mut card);
        let boot_applied_seq = card.applied_seq;
        Slot {
            dir: self.thread_dir(&id),
            id,
            card,
            fold,
            health,
            header_end: 0,
            len: 0,
            synced_len: 0,
            log_key: NEXT_LOG_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            log_gen: 0,
            log_file_id: None,
            swap_uncertain: false,
            unconfirmed_cancels: Vec::new(),
            unsettled: false,
            durable_dirty: false,
            stale: false,
            cache_error: None,
            hints: BTreeMap::new(),
            last_checkpoint: None,
            hot_checkpoint_bytes: 0,
            compacting: false,
            #[cfg(windows)]
            log_snapshots: Arc::default(),
            cold_seq: None,
            native_loaded: true,
            boot_applied_seq,
            recorded_boot_bound: false,
            subs: Vec::new(),
        }
    }

    pub(super) fn insert_slot(&self, slot: Slot) {
        let mut slot = slot;
        // A card cached by an older build can lack a count the fold now derives (step 3h-2
        // `openResends`): correct it before installing the card in memory.
        fold::refresh_counts(&mut slot.card, &slot.fold);
        let id = slot.id.clone();
        {
            let mut shared = lock(&self.shared);
            // Cards keep their stored cardSeq; new or out-of-range ones get the next one.
            let publish = slot.card.card_seq == 0 || slot.card.card_seq >= shared.next_card_seq;
            shared.put(&mut slot.card, &slot.fold, publish);
            shared.next_card_seq = shared.next_card_seq.max(slot.card.card_seq + 1);
        }
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, Arc::new(Mutex::new(slot)));
    }

    pub(super) fn load_row(
        &self,
        row: index::Row,
        clean_doc: Option<CardFile>,
        to_recover: &mut Vec<ThreadId>,
        report: &mut StartupReport,
    ) -> Result<()> {
        let id = ThreadId::new(row.id.clone());
        let needs_check = row.dirty || row.creating || row.active_run;
        // A create in progress never trusts a cached card: the row may still hold the card of an
        // earlier thread with the same id.
        let doc = if row.creating {
            None
        } else if !needs_check {
            clean_doc
        } else {
            row.doc.as_deref().and_then(index::decode_doc)
        };
        match doc {
            Some(file) if !needs_check => {
                let mut slot = self.new_slot(id, file.card, file.fold, Health::Unverified);
                slot.native_loaded = false;
                self.insert_slot(slot);
            }
            Some(file) => {
                let mut slot = self.new_slot(id.clone(), file.card, file.fold, Health::Unverified);
                slot.durable_dirty = row.dirty;
                slot.native_loaded = false;
                self.insert_slot(slot);
                to_recover.push(id);
            }
            None => {
                // No usable cached card: a create in progress, or a row to rebuild from the folder.
                let dir = self.thread_dir(&id);
                let log_path = dir.join(LOG_FILE);
                let dir_meta = self.probe(&dir)?;
                let log_meta = match dir_meta {
                    Some(_) => self.probe(&log_path)?,
                    None => None,
                };
                if row.creating {
                    // Abandon only a create that provably never committed its one log write.
                    // The handle that decides is identity-checked first (review R1 P1-4): when
                    // its identity cannot be read the folder and the row stay, reported.
                    let committed = match log_meta {
                        None => false,
                        Some(_) => match self.create_committed(&id, &log_path) {
                            Ok(committed) => committed,
                            Err(e) if is_refusal(&e) => {
                                report.leave(&id, refusal_detail(&e));
                                return Ok(());
                            }
                            Err(e) => return Err(e),
                        },
                    };
                    if !committed {
                        if self.read_only.is_some() {
                            report
                                .leave(&id, "unfinished create kept: the data folder is read-only");
                            return Ok(());
                        }
                        self.abandon_create(&id)?;
                        report.abandoned_creates.push(row.id);
                        return Ok(());
                    }
                } else if dir_meta.is_none() {
                    if self.read_only.is_some() {
                        report.leave(&id, "unfinished delete kept: the data folder is read-only");
                        return Ok(());
                    }
                    self.finish_missing_folder_delete(&id)?;
                    report.removed_deleted.push(row.id);
                    return Ok(());
                } else if log_meta.is_none() {
                    report.corrupt.push(Problem {
                        thread_id: row.id,
                        detail: "goat.jsonl is missing".into(),
                    });
                    return Ok(());
                }
                match self.replay_folder(&id, None) {
                    Ok(Some(replayed)) => {
                        if let Some(note) = &replayed.untouched {
                            report.leave(&id, note.clone());
                        }
                        let mut slot = self.new_slot(
                            id.clone(),
                            replayed.card,
                            replayed.fold,
                            Health::Unverified,
                        );
                        slot.health = replayed.health;
                        slot.log_file_id = replayed.identity;
                        slot.durable_dirty = row.dirty;
                        self.insert_slot(slot);
                        to_recover.push(id);
                    }
                    Ok(None) => report.corrupt.push(Problem {
                        thread_id: row.id,
                        detail: "no thread.created line".into(),
                    }),
                    Err(e) if is_refusal(&e) => report.leave(&id, refusal_detail(&e)),
                    Err(StoreError::CorruptLog { detail, .. }) => report.corrupt.push(Problem {
                        thread_id: row.id,
                        detail,
                    }),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    /// A dirty row whose folder is gone: make the rename durable first (a power loss could still
    /// undo it), then clear this thread's leftover trash and drop the row. A failed sync fails
    /// `open` and keeps the row.
    pub(super) fn finish_missing_folder_delete(&self, id: &ThreadId) -> Result<()> {
        self.sync_threads_dir()?;
        self.clear_trash(id)?;
        lock(&self.shared).index.delete(id.as_str())?;
        Ok(())
    }

    /// Sync `threads/` so earlier renames (deletes moving folders to trash) survive a power loss.
    pub(super) fn sync_threads_dir(&self) -> Result<()> {
        if self.faults().fail_delete_dir_sync {
            return Err(StoreError::Io(injected("threads directory sync")));
        }
        if self.opts.fsync {
            sync_dir(&self.threads_dir())?;
        }
        Ok(())
    }

    /// Reconcile any durable `.restore-intent-<id>` markers left by a crash during
    /// `restore_thread_dir`. If the folder was renamed into `threads/<id>` before `cards.sqlite`
    /// recorded its row, finish indexing it (or roll back an incomplete/corrupt folder so the
    /// delete receipt remains retryable).
    pub(super) fn reconcile_restore_intents(&self, report: &mut StartupReport) -> Result<()> {
        let mut entries = Vec::new();
        for entry in self.thread_entries()? {
            let name = entry.file_name();
            if let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_prefix(RESTORE_INTENT_PREFIX))
            {
                entries.push((id.to_owned(), entry));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (id, entry) in entries {
            let id_str = id.as_str();
            let intent_path = entry.path();
            if self.read_only.is_some() {
                report.leave(
                    &ThreadId::new(id_str),
                    "interrupted restore not reconciled: the data folder is read-only",
                );
                continue;
            }
            if validate_thread_id(id_str).is_err() {
                let _ = fs::remove_file(&intent_path);
                continue;
            }
            let id = ThreadId::new(id_str);
            if self.slot(&id).is_some() {
                let _ = fs::remove_file(&intent_path);
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                continue;
            }
            let dir = self.thread_dir(&id);
            if self.probe(&dir)?.is_none() {
                let _ = fs::remove_file(&intent_path);
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                continue;
            }
            // The staged folder was renamed into place before a crash prevented index upsert.
            // Sync threads/ first so the rename is durable, then finish indexing or roll back.
            self.sync_threads_dir()?;
            let rollback_unindexed = || -> Result<()> {
                let trash = self.threads_dir().join(format!(
                    ".trash-restore-{}-{}",
                    id.as_str(),
                    new_uuid()
                ));
                if fs::rename(&dir, &trash).is_ok() {
                    self.sync_threads_dir()?;
                    let _ = fs::remove_dir_all(&trash);
                } else {
                    let _ = fs::remove_dir_all(&dir);
                }
                let _ = fs::remove_file(&intent_path);
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                Ok(())
            };

            let replayed = match self.replay_folder(&id, None) {
                Ok(Some(replayed)) => replayed,
                // Refused by the write gate: nothing is known to be wrong with the folder, so it
                // is neither indexed nor rolled back; the next start tries again.
                Err(e) if is_refusal(&e) => {
                    report.leave(&id, refusal_detail(&e));
                    continue;
                }
                Ok(None) | Err(StoreError::CorruptLog { .. }) => {
                    rollback_unindexed()?;
                    continue;
                }
                Err(err) => return Err(err),
            };
            let mut slot = self.new_slot(id.clone(), replayed.card, replayed.fold, replayed.health);
            slot.header_end = replayed.tail.header_end;
            slot.len = replayed.tail.len;
            slot.synced_len = 0;
            slot.log_file_id = replayed.identity;
            if self.opts.fsync {
                sync_tree(&dir)?;
            }
            self.persist_durable(&mut slot)?;
            self.insert_slot(slot);
            report.repaired.push(Repaired {
                thread_id: id.to_string(),
                repair: "reconciled interrupted restore".into(),
            });
            let _ = fs::remove_file(&intent_path);
            if self.opts.fsync {
                let _ = sync_dir(&self.threads_dir());
            }
        }
        Ok(())
    }

    /// Remove every leftover `.trash-*` and `.restore-staging-*` folder once the renames that
    /// made them are durable. A crash after a delete dropped its row, a same-id create after a
    /// delete whose rename sync failed, or an interrupted restore staging copy leaves folders no
    /// row points at. A failed sync keeps the trash for a later start.
    pub(super) fn sweep_trash(&self) -> Result<()> {
        let mut trash = Vec::new();
        for entry in fs::read_dir(self.threads_dir())? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(".trash-") || n.starts_with(RESTORE_STAGING_PREFIX))
            {
                trash.push(entry.path());
            }
        }
        if trash.is_empty() || self.sync_threads_dir().is_err() {
            return Ok(());
        }
        for path in trash {
            let _ = fs::remove_dir_all(path);
        }
        Ok(())
    }

    /// Remove this thread's leftover trash folders. Call only after `sync_threads_dir` succeeded.
    pub(super) fn clear_trash(&self, id: &ThreadId) -> Result<()> {
        let prefix = format!(".trash-{}-", id.as_str());
        for entry in fs::read_dir(self.threads_dir())? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(&prefix))
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(())
    }

    /// Metadata of `path`: `None` when it does not exist; any other error propagates.
    pub(super) fn probe(&self, path: &Path) -> Result<Option<fs::Metadata>> {
        if self.faults().fail_log_reads {
            return Err(StoreError::Io(injected("probe")));
        }
        match fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(meta)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// True when the log holds a newline-terminated first event line: `create_thread` writes the
    /// header and `thread.created` in one write, so anything less never committed.
    ///
    /// On a writable store the handle's identity is read before its contents are (the write gate's
    /// H): an unreadable identity is the write gate's refusal, and nothing is decided from it.
    pub(super) fn create_committed(&self, id: &ThreadId, path: &Path) -> Result<bool> {
        use std::io::Read;
        let mut file = self.open_log_read(path)?;
        if self.read_only.is_none() && self.handle_identity(&file, path).is_none() {
            return Err(self.identity_refusal(id, path.parent().unwrap_or(path)));
        }
        let mut buf = [0u8; 64 * 1024];
        let mut newlines = 0;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                return Ok(false);
            }
            newlines += buf[..n].iter().filter(|&&b| b == b'\n').count();
            if newlines >= 2 {
                return Ok(true);
            }
        }
    }

    /// Drop a create that never committed. The row may also cover an earlier delete of the same
    /// id whose rename was never synced, so `threads/` is synced before anything is removed; a
    /// failed sync fails `open` and keeps the row and any trash.
    pub(super) fn abandon_create(&self, id: &ThreadId) -> Result<()> {
        self.sync_threads_dir()?;
        let dir = self.thread_dir(id);
        if self.probe(&dir)?.is_some() {
            let trash =
                self.threads_dir()
                    .join(format!(".trash-{}-{}", id.as_str(), random_hex(8)));
            fs::rename(&dir, &trash)?;
            self.sync_threads_dir()?;
        }
        self.clear_trash(id)?;
        lock(&self.shared).index.delete(id.as_str())?;
        Ok(())
    }
}

impl Store {
    /// Older clean index rows and compacted checkpoints may end in the bot's silent control.
    /// Only those cards need history on first read. Keep the normal fold, metadata and log
    /// untouched. A new card sequence also corrects a client resuming from an old cursor.
    pub(super) fn recover_bot_preview(&self, slot: &mut Slot, report: &mut StartupReport) {
        let recovered = self
            .ensure_ready(slot)
            .and_then(|()| self.bot_preview_history(slot));
        let mut shared = lock(&self.shared);
        match recovered {
            Ok((card, news)) => {
                slot.card.latest_answer_excerpt = card.latest_answer_excerpt;
                slot.card.last_activity_at = card.last_activity_at;
                shared
                    .cards
                    .rollups
                    .replace_news(slot.id.as_str(), news, slot.card.applied_seq);
                // Let the ordinary checked cache writer save the corrected projection.
                slot.stale = self.read_only.is_none();
                report.refolded.push(slot.id.to_string());
            }
            Err(err) => {
                report.leave(&slot.id, format!("could not recover bot preview: {err}"));
                slot.card.latest_answer_excerpt.clear();
            }
        }
        shared.put(&mut slot.card, &slot.fold, true);
    }

    fn bot_preview_history(&self, slot: &Slot) -> Result<(ThreadCard, u64)> {
        let corrupt = |detail: String| StoreError::CorruptLog {
            thread: slot.id.to_string(),
            detail,
        };
        let mut state = None;
        let mut news = 0;
        let mut through = 0;
        // Stream the sealed and hot lines in order. A checkpoint can itself have the bad
        // excerpt, so apply it like any other event instead of seeding the replay from it.
        self.each_raw_line(slot, |raw| {
            let parsed = line::decode(raw).map_err(corrupt)?;
            if parsed.seq() != through + 1 {
                return Err(corrupt("missing history before bot preview".into()));
            }
            through = parsed.seq();
            let line = match parsed {
                Parsed::Event(line) => line,
                Parsed::Skip { .. } => return Ok(()),
                Parsed::Unsupported { seq, v, kind } => {
                    return Err(StoreError::UnsupportedEvent {
                        thread: slot.id.to_string(),
                        seq,
                        v,
                        kind,
                    });
                }
            };
            if crate::rollups::is_news_for(&line, true) {
                news = line.seq;
            }
            match (&line.event, &mut state) {
                (LogEvent::ThreadCreated(created), None) if line.seq == 1 => {
                    state = Some(fold::initial(
                        &slot.id,
                        created,
                        &slot.card.epoch,
                        line.seq,
                        &line.at,
                    ));
                }
                (_, Some((card, fold))) => fold::apply(card, fold, &line),
                _ => return Err(corrupt("missing thread.created".into())),
            }
            Ok(())
        })?;
        match state {
            Some((card, _)) if through == slot.card.applied_seq => Ok((card, news)),
            _ => Err(corrupt("bot preview head mismatch".into())),
        }
    }
}
