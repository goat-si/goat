//! Persisting logs and caches, creating threads and restoring a thread folder.

use super::*;

impl Store {
    /// Write card.json and the index row for the slot's current state, after syncing the log.
    /// The row stays dirty while a run is active. card.json is replaced atomically but not synced:
    /// startup trusts the index row, and a card.json lost to power failure is refolded on rebuild.
    pub(super) fn persist(&self, slot: &mut Slot) -> Result<()> {
        self.sync_log(slot)?;
        self.write_cache(slot)
    }

    /// Durable variant of [`Self::persist`] used when committing a restore before unlinking its
    /// `.restore-intent-*` marker: syncs the log, syncs `card.json`, and commits the SQLite index
    /// row with `PRAGMA synchronous=FULL`.
    pub(super) fn persist_durable(&self, slot: &mut Slot) -> Result<()> {
        self.sync_log(slot)?;
        self.write_cache_inner(slot, true)
    }

    /// Sync the log up to its current length. A failure poisons the thread: the outcome of the
    /// last write is uncertain until a reopen checks the actual tail.
    pub(super) fn sync_log(&self, slot: &mut Slot) -> Result<()> {
        if !self.opts.fsync || slot.synced_len >= slot.len {
            slot.synced_len = slot.len;
            return Ok(());
        }
        // A read-only store wrote nothing and syncs nothing.
        if self.read_only.is_some() {
            return Ok(());
        }
        let open = lock(&self.writers).get((slot.log_key, slot.log_gen));
        let file = match open {
            Some(file) => Ok(file),
            // The checked append handle, so the durability claim is about the file this run
            // checked (the write gate's H).
            None if slot.log_file_id.is_some() => match self.writer(slot) {
                Ok(file) => Ok(file),
                Err(e) if is_refusal(&e) => return Err(e),
                Err(StoreError::CorruptLog { detail, thread }) if detail == REPLACED_OUTSIDE => {
                    return Err(quarantine(slot, StoreError::CorruptLog { thread, detail }));
                }
                Err(StoreError::Io(e)) => Err(e),
                Err(e) => return Err(e),
            },
            // No identity could be read in this run: an fsync writes no bytes, so it may run on
            // the path (it only makes bytes an earlier process wrote durable).
            None => log::open_append(&slot.log_path()).map(Arc::new),
        };
        let result = file.and_then(|file| self.sync_file(&file));
        match result {
            Ok(()) => {
                slot.synced_len = slot.len;
                Ok(())
            }
            Err(e) => {
                slot.health = Health::Poisoned(e.to_string());
                self.drop_writer(slot);
                // The poisoned thread is reported by every flush from now on.
                self.want_flush();
                Err(e.into())
            }
        }
    }

    /// Write card.json and the index row (the log must already be synced through appliedSeq).
    pub(super) fn write_cache(&self, slot: &mut Slot) -> Result<()> {
        self.write_cache_inner(slot, false)
    }

    pub(super) fn write_cache_inner(&self, slot: &mut Slot, durable: bool) -> Result<()> {
        // A read-only store keeps its caches in memory only (the slot stays stale).
        if self.read_only.is_some() {
            return Ok(());
        }
        if self.faults().fail_cache_writes {
            return Err(StoreError::Io(injected("card.json write")));
        }
        debug_assert!(
            slot.native_loaded,
            "cache write before native agents were restored"
        );
        // LH: card.json and the row describe the hot log; they are written only while it passes
        // the same identity check an append makes.
        self.writer(slot)?;
        let doc = card_doc(&slot.card, &slot.fold)?;
        atomic_write(
            &slot.dir.join(CARD_FILE),
            doc.as_bytes(),
            durable && self.opts.fsync,
        )?;
        let active = needs_startup_check(&slot.fold, &slot.card);
        {
            let mut shared = lock(&self.shared);
            let row = index_doc(&slot.card, &slot.fold)?;
            shared.stage_rollups();
            if durable {
                shared
                    .index
                    .upsert_durable(&[(&slot.card, active, active, row)])?;
            } else {
                shared.index.upsert(&[(&slot.card, active, active, row)])?;
            }
            // Through put, never a plain overwrite: the slot's card can be behind the held
            // one (a parent republished for a child's change keeps its slot card), so the held
            // cardSeq must not go down, the counts are derived again and the thread's summary
            // (and so its parent's counts) follows what was just cached. Only a card already in
            // the set: a create shows up at its announce.
            if shared.cards.contains_key(&slot.id) {
                let Slot { card, fold, .. } = slot;
                shared.put(card, fold, false);
            }
        }
        slot.durable_dirty = active;
        slot.stale = false;
        slot.cache_error = None;
        Ok(())
    }

    /// Create a thread folder with its log, card.json and index row. Returns the card.
    pub fn create_thread(
        &self,
        id: Option<ThreadId>,
        created: ThreadCreated,
    ) -> Result<ThreadCard> {
        let card = self.create_thread_inner(id, created, u8::MAX, None)?;
        // Its index row counts toward the next maintenance, which a flush runs.
        self.want_flush();
        Ok(card)
    }

    /// [Store::create_thread] for history recorded elsewhere (the GOAT 1 importer, #5518): the
    /// `thread.created` line carries `at` (RFC 3339, written in UTC) instead of the current time,
    /// so the card's `createdAt` is when the thread began there. Everything else is the same.
    pub fn create_thread_at(
        &self,
        id: Option<ThreadId>,
        created: ThreadCreated,
        at: &str,
    ) -> Result<ThreadCard> {
        let (at, _) = line_time(at)?;
        let card = self.create_thread_inner(id, created, u8::MAX, Some(at))?;
        self.want_flush();
        Ok(card)
    }

    pub(super) fn create_thread_inner(
        &self,
        id: Option<ThreadId>,
        created: ThreadCreated,
        stop_after: u8,
        at: Option<String>,
    ) -> Result<ThreadCard> {
        let id = id.unwrap_or_else(|| ThreadId::new(new_uuid()));
        validate_new_thread_id(id.as_str())?;
        let _reservation = self.reserve_create(&id);
        self.create_reserved(id, created, stop_after, at)
    }

    /// Wait until no other create of `id` runs, then hold the id until the guard drops (also on
    /// panic).
    pub(super) fn reserve_create(&self, id: &ThreadId) -> CreateReservation<'_> {
        let mut creating = lock(&self.creating);
        while creating.contains(id) {
            creating = self
                .creating_done
                .wait(creating)
                .unwrap_or_else(|p| p.into_inner());
        }
        creating.insert(id.clone());
        CreateReservation {
            store: self,
            id: id.clone(),
        }
    }

    pub(super) fn create_reserved(
        &self,
        id: ThreadId,
        created: ThreadCreated,
        stop_after: u8,
        at: Option<String>,
    ) -> Result<ThreadCard> {
        if self.slot(&id).is_some() {
            return Err(StoreError::ThreadExists(id.to_string()));
        }
        let dir = self.thread_dir(&id);
        if self.probe(&dir)?.is_some() {
            return Err(StoreError::ThreadExists(id.to_string()));
        }
        let mut created = created;
        created.title = clamp_chars(&created.title, CARD_TITLE_MAX_CHARS);
        let size = serde_json::to_vec(&created)?.len();
        if size > BLOB_THRESHOLD_BYTES {
            return Err(StoreError::PayloadTooLarge(format!(
                "thread.created event is {size} bytes"
            )));
        }
        let created_event = LogEvent::ThreadCreated(Box::new(created.clone()));
        if let Some(field) = crate::known::event(&created_event) {
            return Err(StoreError::InvalidEvent(format!(
                "invalid or unknown value in {field}"
            )));
        }
        // 0. the volume: on one whose file ids the store cannot trust (Windows: not a local NTFS
        // or ReFS drive), or a store open read-only, nothing is created, not even the creation
        // intent.
        self.volume_refusal(&id)?;
        // 1. creation intent
        lock(&self.shared)
            .index
            .mark_durable(id.as_str(), true, true)?;
        if stop_after == 1 {
            return Err(StoreError::InvalidEvent("test stop after step 1".into()));
        }
        // 2. folder
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(StoreError::ThreadExists(id.to_string()));
            }
            Err(e) => return Err(e.into()),
        }
        if stop_after == 2 {
            return Err(StoreError::InvalidEvent("test stop after step 2".into()));
        }
        // 3. log with header + thread.created
        let epoch = Epoch::new(new_uuid());
        let at = match at {
            Some(at) => at,
            None => now_rfc3339()?,
        };
        let first = LogLine::new(1, at.clone(), created_event);
        let bytes = line::encode(&first)?;
        #[cfg(any(test, feature = "testing"))]
        if stop_after == 3 {
            let mut header = serde_json::to_vec(&LogHeader::new(epoch.clone()))?;
            header.truncate(header.len() / 2);
            fs::write(dir.join(LOG_FILE), header)?;
            return Err(StoreError::InvalidEvent("test stop inside step 3".into()));
        }
        // The new log's identity is read from its handle before anything is written; without one
        // the thread is not created: the empty log, the folder and the creation intent go again.
        let path = dir.join(LOG_FILE);
        let file = log::create_empty(&path)?;
        let identity = file
            .metadata()
            .ok()
            .and_then(|meta| self.file_identity(&file, &meta, &path));
        let Some(identity) = identity else {
            drop(file);
            let detail = format!("{LOG_IDENTITY_UNAVAILABLE}: {}", self.identity_hint(&dir));
            let gone = |r: std::io::Result<()>| match r {
                Ok(()) => true,
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            };
            let log_gone = if self.faults().fail_create_cleanup {
                false
            } else {
                gone(fs::remove_file(&path))
            };
            // The creation intent goes only once the empty log and its folder are gone. Otherwise
            // it stays: the next start finds a create that never committed (no first line) and
            // abandons it (StartupReport.abandoned_creates), so the id is not stuck.
            if log_gone && gone(fs::remove_dir(&dir)) {
                let _ = lock(&self.shared).index.delete(id.as_str());
            }
            return Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail,
            });
        };
        let (header_end, len) = log::write_initial(&file, &epoch, &bytes, self.opts.fsync)?;
        drop(file);
        if self.opts.fsync {
            sync_dir(&dir)?;
            sync_dir(&self.threads_dir())?;
        }
        if stop_after == 4 {
            return Err(StoreError::InvalidEvent("test stop after step 4".into()));
        }
        // 4. card.json + row (clears the creation intent)
        let (card, fold) = fold::initial(&id, &created, &epoch, 1, &at);
        let mut slot = self.new_slot(id.clone(), card, fold, Health::Ready);
        slot.header_end = header_end;
        slot.len = len;
        slot.synced_len = len;
        // The identity of the file this store created: the first append handle must match it.
        slot.log_file_id = Some(identity);
        // Nothing is visible until the cache is written; a failure here leaves the committed log for
        // the next start to finish (creating row). The thread is installed with its lock held, so an
        // append or delete on it waits until the card is announced, and the cardSeq is assigned in
        // the same step as the announcement, so no card cursor can pass over it.
        self.persist(&mut slot)?;
        let entry = Arc::new(Mutex::new(slot));
        let mut installed = lock(&entry);
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, entry.clone());
        let pause = lock(&self.create_pause).clone();
        if let Some((reached, release)) = pause {
            reached.wait();
            release.wait();
        }
        {
            let installed = &mut *installed;
            lock(&self.shared).put(&mut installed.card, &installed.fold, true);
        }
        Ok(installed.card.clone())
    }

    /// Atomically restore a soft-deleted thread from a fully staged directory (on the same
    /// filesystem under `threads/.restore-staging-*`), preserving the original log epoch,
    /// sequence numbers, timestamps, blobs, and attachments before publishing the card.
    ///
    /// Persists a durable `.restore-intent-<id>` marker before renaming into `threads/<id>` so a
    /// crash between rename and index commit is reconciled on startup or retry, and rolls back
    /// cleanly on any post-rename error including directory sync failure.
    pub fn restore_thread_dir(&self, id: &ThreadId, staged_dir: &Path) -> Result<ThreadCard> {
        validate_new_thread_id(id.as_str())?;
        let _guard = self.reserve_create(id);
        // V: nothing is published (or cleared, or marked) on a read-only store or an unsupported
        // volume. The host checks the same before it stages anything.
        self.volume_refusal(id)?;
        if self.slot(id).is_some() {
            return Err(StoreError::ThreadExists(id.to_string()));
        }
        let dir = self.thread_dir(id);
        let intent_path = self.restore_intent_path(id);
        if self.probe(&dir)?.is_some() {
            // If an earlier interrupted restore left an unindexed folder paired with a restore
            // intent marker (and no live slot/index row), clear it so retry can publish cleanly.
            if self.probe(&intent_path)?.is_some() {
                let trash = self.threads_dir().join(format!(
                    ".trash-restore-{}-{}",
                    id.as_str(),
                    new_uuid()
                ));
                fs::rename(&dir, &trash)?;
                self.sync_threads_dir()?;
                let _ = fs::remove_dir_all(&trash);
            } else {
                return Err(StoreError::ThreadExists(id.to_string()));
            }
        }
        // Verify the staged log is readable and intact, and durably sync the entire staged tree
        // (log, sealed segments, blobs, attachments, nested dirs) BEFORE publishing into threads/<id>.
        // H: the staged log's identity is read on the handle that verifies (and may repair) it;
        // without one nothing is published. The rename keeps it, so the published log must show
        // the same identity.
        let staged_log = staged_dir.join(LOG_FILE);
        let staged = self.verify_tail_checked(id, &staged_log, None)?;
        let Some(staged_id) = staged.identity else {
            return Err(self.identity_refusal(id, staged_dir));
        };
        // Windows cannot move a folder with an open file in it.
        drop(staged);
        if self.opts.fsync {
            sync_tree(staged_dir)?;
        }

        // Write a durable restore intent marker before renaming staged_dir into threads/<id>.
        atomic_write(&intent_path, id.as_str().as_bytes(), self.opts.fsync)?;
        if self.opts.fsync {
            sync_dir(&self.threads_dir())?;
        }
        if let Err(err) = fs::rename(staged_dir, &dir) {
            let _ = fs::remove_file(&intent_path);
            if self.opts.fsync {
                let _ = sync_dir(&self.threads_dir());
            }
            return Err(err.into());
        }

        let rollback = || {
            let trash =
                self.threads_dir()
                    .join(format!(".trash-restore-{}-{}", id.as_str(), new_uuid()));
            if fs::rename(&dir, &trash).is_ok() {
                if self.opts.fsync {
                    let _ = sync_dir(&self.threads_dir());
                }
                let _ = fs::remove_dir_all(&trash);
            } else {
                let _ = fs::remove_dir_all(&dir);
            }
            let _ = fs::remove_file(&intent_path);
            if self.opts.fsync {
                let _ = sync_dir(&self.threads_dir());
            }
        };

        if let Err(err) = self.sync_threads_dir() {
            rollback();
            return Err(err);
        }

        // Replayed through the gate against the staged identity: a published log that is not the
        // staged file (or whose identity cannot be read now) is rolled back.
        let replayed = match self.replay_folder(id, Some(staged_id)) {
            Ok(Some(replayed)) if replayed.identity == Some(staged_id) => replayed,
            Ok(Some(_)) => {
                rollback();
                return Err(self.identity_refusal(id, &dir));
            }
            Ok(None) => {
                rollback();
                return Err(StoreError::CorruptLog {
                    thread: id.to_string(),
                    detail: "restored log has no thread.created line".into(),
                });
            }
            Err(err) => {
                rollback();
                return Err(err);
            }
        };

        let mut slot = self.new_slot(id.clone(), replayed.card, replayed.fold, replayed.health);
        slot.header_end = replayed.tail.header_end;
        slot.len = replayed.tail.len;
        slot.synced_len = 0;
        slot.log_file_id = Some(staged_id);
        if let Err(err) = self.persist_durable(&mut slot) {
            rollback();
            return Err(err);
        }

        let entry = Arc::new(Mutex::new(slot));
        let mut installed = lock(&entry);
        self.slots
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id.clone(), entry.clone());
        {
            let installed = &mut *installed;
            lock(&self.shared).put(&mut installed.card, &installed.fold, true);
        }
        let card = installed.card.clone();
        drop(installed);
        let _ = fs::remove_file(&intent_path);
        if self.opts.fsync {
            let _ = sync_dir(&self.threads_dir());
        }
        Ok(card)
    }
}
