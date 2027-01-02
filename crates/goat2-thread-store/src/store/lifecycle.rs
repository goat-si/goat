use super::*;

impl Store {
    /// Register the callback the store makes whenever something waits for [Store::flush]: an
    /// append (a batched card, an index row), a cache write to retry, or a thread still stale or
    /// poisoned after a flush. It is called once at registration, so whatever `open` left is
    /// flushed too. A host can then sleep between flushes instead of polling (P4-B, 0 Hz idle).
    pub fn set_flush_waker(&self, waker: FlushWaker) {
        *lock(&self.flush_waker) = Some(waker);
        self.want_flush();
    }

    /// Tell the registered flusher there is something to flush (no-op without one).
    pub(crate) fn want_flush(&self) {
        let waker = lock(&self.flush_waker).clone();
        if let Some(waker) = waker {
            waker();
        }
    }

    /// Whether a store holds `root`'s lock right now, for a caller that waits without blocking
    /// its thread (an async runtime) before [Store::open], which keeps its own wait and stays the
    /// authority. A probe: a free lock is taken for a moment and let go at once, a held one is
    /// left alone; false while there is no lock file yet.
    pub fn lock_held(root: impl AsRef<Path>) -> Result<bool> {
        let file = match fs::File::open(root.as_ref().join(LOCK_FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                Ok(false)
            }
            Err(fs::TryLockError::WouldBlock) => Ok(true),
            Err(fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    /// Open (or create) a store at `root`. Takes an exclusive lock, loads the card index (or
    /// rebuilds it from the folders), recovers dirty / active threads and settles runs that were
    /// active when the previous process ended.
    pub fn open(root: impl AsRef<Path>, opts: StoreOptions) -> Result<(Store, StartupReport)> {
        Self::open_inner(root.as_ref(), opts, false)
    }

    /// [Store::open], but the card index is discarded first and every card is rebuilt from its
    /// thread folder (`goat2 doctor --reindex-threads`, #5518). `cards.sqlite` is a cache: the
    /// folders are the truth. A read-only store never has an index file and opens as usual.
    pub fn open_reindexing(
        root: impl AsRef<Path>,
        opts: StoreOptions,
    ) -> Result<(Store, StartupReport)> {
        Self::open_inner(root.as_ref(), opts, true)
    }

    fn open_inner(
        root: &Path,
        opts: StoreOptions,
        reindex: bool,
    ) -> Result<(Store, StartupReport)> {
        let t_total = Instant::now();
        let root = root.to_path_buf();
        evict_segment_cache_prefix(&root);
        let mut timings = StartupTimings::default();
        let t = Instant::now();
        // Coordinator decision 1 (goat2_win_store_write_gate), checked before anything else: on a
        // volume whose file ids cannot be trusted the store opens read-only and writes nothing at
        // all in the data folder (no threads/, no lock file, no index change), and refuses every
        // thread write with the move hint.
        let read_only = volume_problem_with(&opts.faults, &root);
        let lock_path = root.join(LOCK_FILE);
        let lock_file = if read_only.is_none() {
            fs::create_dir_all(root.join(THREADS_DIR))?;
            Some(
                fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(&lock_path)?,
            )
        } else {
            // An existing lock file is locked through a read-only handle; none is created.
            match fs::File::open(&lock_path) {
                Ok(file) => Some(file),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            }
        };
        // A lock that goes away within LOCK_WAIT is not a second holder. A child spawned by any
        // thread shares the open lock file from fork until exec (O_CLOEXEC closes it only at exec):
        // StoreLock's explicit unlock on drop covers that for a store this process dropped, and the
        // wait covers a previous process that is still exiting. A real second store is still
        // refused, LOCK_WAIT later.
        let deadline = Instant::now() + LOCK_WAIT;
        while let Some(lock_file) = &lock_file {
            match lock_file.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(LOCK_POLL);
                }
                Err(fs::TryLockError::WouldBlock) => return Err(StoreError::Locked),
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        let lock_file = lock_file.map(StoreLock);
        timings.lock_ms = ms(t);

        let t = Instant::now();
        // A read-only store never opens cards.sqlite at all (review R2 P1-3): another process may
        // write it at any time, and an immutable read would not see that. The rows are always
        // built in memory from the thread folders.
        let (mut index, rebuild) = if read_only.is_some() {
            (
                Index::in_memory()?,
                Some(RebuildReason::ReadOnly(
                    "cards.sqlite is not opened; rows built in memory from the thread folders"
                        .into(),
                )),
            )
        } else if reindex {
            let path = root.join(INDEX_FILE);
            let (mut index, rebuilt) = Index::open_with_preflight_limit(
                &path,
                opts.fsync,
                opts.migration_preflight_max_bytes,
            )?;
            // Only recreate when `Index::open` loaded an existing index; if `Index::open` already
            // backed up and recreated a corrupt/mismatched DB, calling `recreate` again would
            // overwrite `cards.sqlite.pre-rebuild.bak` with the newly created empty database.
            if rebuilt.is_none() {
                index.recreate_with_preflight_limit(&path, opts.migration_preflight_max_bytes)?;
            }
            (index, Some(RebuildReason::Requested))
        } else {
            Index::open_with_preflight_limit(
                &root.join(INDEX_FILE),
                opts.fsync,
                opts.migration_preflight_max_bytes,
            )?
        };
        timings.index_open_ms = ms(t);

        let epoch = Epoch::new(new_uuid());
        let event_log = if read_only.is_none() {
            index.set_meta("epoch", epoch.as_str())?;
            index.record_event_log_boot(None)?
        } else {
            index::event_log_lineage::EventLogLineage::ephemeral(0)
        };
        let initial_faults = opts.faults;
        let max_open_logs = opts.max_open_logs;
        let store = Store {
            cold_log: Default::default(),
            root,
            opts,
            read_only,
            later_untouched: Mutex::new(Vec::new()),
            _lock: lock_file,
            slots: RwLock::new(HashMap::new()),
            shared: Mutex::new(Shared {
                index,
                epoch,
                event_log,
                lineage_cache: lineage_cache::LineageLruCache::default(),
                next_card_seq: 1,
                cards: Default::default(),
                last_deletion_seq: 0,
                subs: Vec::new(),
                summaries: HashMap::new(),
                kids: HashMap::new(),
                loading: true,
            }),
            crashed: std::sync::atomic::AtomicBool::new(false),
            cleanly_closed: std::sync::atomic::AtomicBool::new(false),
            logs_opened: std::sync::atomic::AtomicU64::new(0),
            faults: Mutex::new(initial_faults),
            index_complete: std::sync::atomic::AtomicBool::new(true),
            create_pause: Mutex::new(None),
            delete_pause: Mutex::new(None),
            creating: Mutex::new(HashSet::new()),
            creating_done: std::sync::Condvar::new(),
            compact_pause: Mutex::new(None),
            compact_queue: Arc::default(),
            sync_group: SyncGroup::default(),
            writers: Mutex::new(crate::writers::Writers::new(max_open_logs)),
            flush_waker: Mutex::new(None),
            passes: Default::default(),
        };
        store.seed_rollups();
        let mut report = StartupReport::empty();
        report.read_only = store.read_only.as_ref().map(|p| p.message.clone());

        let mut to_recover: Vec<ThreadId> = Vec::new();
        // Every index row's id, loaded or not, for the scan of folders the index lacks.
        let mut indexed: HashSet<String> = HashSet::new();
        match rebuild {
            Some(reason) => {
                let t = Instant::now();
                let complete = store.rebuild_from_folders(&mut report)?;
                report.index = IndexOutcome::Rebuilt {
                    reason: reason.to_string(),
                    complete,
                };
                timings.rebuild_ms = ms(t);
            }
            None => {
                let t = Instant::now();
                let rows = {
                    let shared = lock(&store.shared);
                    match shared.index.load_all() {
                        Ok(rows) => Ok(rows),
                        Err(e) if index::is_corruption(&e) || index::is_damaged_row(&e) => {
                            Err(RebuildReason::Corrupt(e.to_string()))
                        }
                        Err(e) => return Err(e.into()),
                    }
                };
                match rows {
                    Ok(rows) => {
                        let mut rows = rows.into_iter();
                        while rows.len() != 0 {
                            // Bound transient decoded cards on large installations.
                            let batch: Vec<_> = rows.by_ref().take(1024).collect();
                            indexed.extend(batch.iter().map(|row| row.id.clone()));
                            let decoded = index::decode_clean_rows(&batch)?;
                            for (row, doc) in batch.into_iter().zip(decoded) {
                                store.load_row(row, doc, &mut to_recover, &mut report)?;
                            }
                        }
                        timings.load_ms = ms(t);
                    }
                    Err(reason) => {
                        // Corruption found while reading rows: recreate and rebuild.
                        let t = Instant::now();
                        {
                            let mut shared = lock(&store.shared);
                            if store.read_only.is_some() {
                                // Read-only: the file stays as it is; the rows go to memory.
                                shared.index = Index::in_memory()?;
                            } else {
                                let path = store.root.join(INDEX_FILE);
                                shared.index.recreate_with_preflight_limit(
                                    &path,
                                    store.opts.migration_preflight_max_bytes,
                                )?;
                                let epoch = shared.epoch.clone();
                                shared.index.set_meta("epoch", epoch.as_str())?;
                                shared.event_log = shared.index.record_event_log_boot(None)?;
                            }
                        }
                        {
                            let mut shared = lock(&store.shared);
                            shared.cards.clear();
                            shared.summaries.clear();
                            shared.kids.clear();
                            shared.lineage_cache.clear();
                        }
                        store
                            .slots
                            .write()
                            .unwrap_or_else(|p| p.into_inner())
                            .clear();
                        to_recover.clear();
                        let complete = store.rebuild_from_folders(&mut report)?;
                        report.index = IndexOutcome::Rebuilt {
                            reason: reason.to_string(),
                            complete,
                        };
                        timings.rebuild_ms = ms(t);
                    }
                }
            }
        }

        // Durably record the current OS boot ID before any startup settlement or hot append runs
        // under `synchronous=NORMAL`, so an unclean OS power loss/reboot is detected on next open.
        if store.read_only.is_none()
            && let Some(boot_id) = index::os_boot_id()
        {
            lock(&store.shared)
                .index
                .set_meta_durable(index::META_UNCLEAN_BOOT_ID, boot_id)?;
        }

        store.reconcile_restore_intents(&mut report)?;

        // A loaded index trusts its rows; folders put in threads/ by something else are indexed
        // here. A rebuild above already listed every folder.
        if matches!(report.index, IndexOutcome::Loaded) {
            let t = Instant::now();
            store.index_missing_folders(&indexed, &mut report)?;
            timings.rescan_ms = ms(t);
        }

        let t = Instant::now();
        for id in to_recover {
            store.recover_startup(&id, &mut report)?;
        }
        timings.recover_ms = ms(t);

        let t = Instant::now();
        let active: Vec<Arc<Mutex<Slot>>> = store
            .slots
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        for slot in active {
            let mut slot = lock(&slot);
            if slot.card.kind == ThreadKind::Bot
                && fold::silence::is_no_reply_placeholder(&slot.card.latest_answer_excerpt)
            {
                store.recover_bot_preview(&mut slot, &mut report);
            }
            if !matches!(slot.health, Health::Ready) {
                // Not checked now (a clean row, or a log whose identity could not be read).
                slot.unsettled =
                    store.read_only.is_none() && matches!(slot.health, Health::Unverified);
                continue;
            }
            if store.read_only.is_some() {
                if needs_startup_check(&slot.fold, &slot.card) {
                    report.leave(&slot.id, "not settled: the data folder is read-only");
                }
                continue;
            }
            let Settlement { events, run } =
                match store.settlement(&slot, recover_thread::HOST_RESTARTED) {
                    Ok(settlement) => settlement,
                    Err(e) if is_refusal(&e) => {
                        store.leave_unsettled(&mut slot, &e, &mut report);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
            if !events.is_empty()
                && store.settle(&mut slot, events, &mut report)?
                && let Some((run_id, outcome)) = run
            {
                report.settled.push(Settled {
                    thread_id: slot.id.to_string(),
                    run_id: run_id.to_string(),
                    outcome,
                });
            }
        }
        timings.settle_ms = ms(t);

        if store.read_only.is_none() {
            store.sweep_trash()?;
        }

        {
            let mut shared = lock(&store.shared);
            // From here on a parent whose child counts change is republished at a new cardSeq.
            shared.loading = false;
            report.threads = shared.cards.len();
        }
        store.finish_rollups();
        report.logs_opened = store.logs_opened.load(std::sync::atomic::Ordering::Relaxed);
        timings.total_ms = ms(t_total);
        report.timings = timings;
        Ok((store, report))
    }

    pub(super) fn threads_dir(&self) -> PathBuf {
        self.root.join(THREADS_DIR)
    }

    /// Scan the active run in `slot`'s hot log for persisted `TurnItemBody::UserMessage` echoes
    /// matching legacy accepted steers (runs written before `input.steer_read` existed). Each
    /// recorded echo is consumed at most once, matching by exact `message_id`/`item_id` ==
    /// `input_id` first and then by exact non-empty text appearing after the steer's acceptance
    /// sequence in the same `run_id`.
    pub(super) fn recover_echoed_steers(
        &self,
        slot: &Slot,
        run_id: &RunId,
    ) -> Result<std::collections::HashSet<InputId>> {
        if slot.len <= slot.header_end || slot.fold.steered_inputs.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let path = slot.log_path();
        let file = log::open_read(&path)?;
        if self.read_only.is_none() {
            // Handle re-opened by path whose contents drive settlement events: must match the
            // hot log identity checked for this slot.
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
        struct UserEcho {
            seq: u64,
            item_id: String,
            message_id: String,
            text: String,
            used: bool,
        }
        let mut accepted_seq: HashMap<InputId, u64> = HashMap::new();
        let mut echoes: Vec<UserEcho> = Vec::new();
        log::scan_back(&file, slot.header_end, slot.len, |_, raw| -> Result<bool> {
            let Ok(Parsed::Event(line)) = line::decode(raw) else {
                return Ok(true);
            };
            match &line.event {
                LogEvent::RunStarted(rs) if &rs.run_id == run_id => return Ok(false),
                LogEvent::Checkpoint(cp) if cp.fold.active_run_id.as_ref() != Some(run_id) => {
                    return Ok(false);
                }
                LogEvent::InputDelivered(d)
                    if &d.run_id == run_id
                        && d.delivered_as == DeliveredAs::Steer
                        && d.outcome == DeliveryOutcome::Accepted =>
                {
                    accepted_seq.entry(d.input_id.clone()).or_insert(line.seq);
                }
                LogEvent::ItemCompleted(ic) if &ic.run_id == run_id => {
                    if let TurnItemBody::UserMessage {
                        message_id, text, ..
                    } = &ic.item.body
                    {
                        echoes.push(UserEcho {
                            seq: line.seq,
                            item_id: ic.item.id.to_string(),
                            message_id: message_id.to_string(),
                            text: text.trim().to_owned(),
                            used: false,
                        });
                    }
                }
                _ => {}
            }
            Ok(true)
        })?;
        // scan_back walks newest -> oldest; reverse to forward chronological order.
        echoes.reverse();

        let mut echoed = std::collections::HashSet::new();
        // Pass 1: exact ID match (`message_id` or `item_id` == `input_id`).
        for steer in &slot.fold.steered_inputs {
            if let Some(echo) = echoes.iter_mut().find(|e| {
                !e.used
                    && (e.message_id == steer.input_id.as_str()
                        || e.item_id == steer.input_id.as_str())
            }) {
                echo.used = true;
                echoed.insert(steer.input_id.clone());
            }
        }
        // Pass 2: exact non-empty text match appearing after the steer was accepted.
        for steer in &slot.fold.steered_inputs {
            if echoed.contains(&steer.input_id) {
                continue;
            }
            let needle = steer.text.trim();
            if needle.is_empty() {
                continue;
            }
            let min_seq = accepted_seq.get(&steer.input_id).copied().unwrap_or(0);
            if let Some(echo) = echoes
                .iter_mut()
                .find(|e| !e.used && e.seq > min_seq && e.text == needle)
            {
                echo.used = true;
                echoed.insert(steer.input_id.clone());
            }
        }
        Ok(echoed)
    }

    pub(super) fn thread_dir(&self, id: &ThreadId) -> PathBuf {
        self.threads_dir().join(id.as_str())
    }

    pub(super) fn restore_intent_path(&self, id: &ThreadId) -> PathBuf {
        self.threads_dir()
            .join(format!("{RESTORE_INTENT_PREFIX}{}", id.as_str()))
    }

    pub(super) fn faults(&self) -> Faults {
        *lock(&self.faults)
    }

    /// Identity of an open log handle at `path` (honours the injected lookup fault).
    pub(super) fn file_identity(
        &self,
        file: &File,
        meta: &std::fs::Metadata,
        path: &Path,
    ) -> Option<FileId> {
        let faults = self.faults();
        if faults.fail_file_id || faults.fake_unsupported_volume {
            return None;
        }
        file_id(file, meta, path)
    }

    /// The volume problem of `dir` (honours the injected unsupported volume).
    pub(super) fn volume_problem(&self, dir: &Path) -> Option<VolumeProblem> {
        volume_problem_with(&self.faults(), dir)
    }

    /// The entries of `threads/`. A read-only store never creates it, so a missing one is empty.
    pub(super) fn thread_entries(&self) -> Result<Vec<fs::DirEntry>> {
        match fs::read_dir(self.threads_dir()) {
            Ok(entries) => Ok(entries.collect::<std::io::Result<_>>()?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.read_only.is_some() => {
                Ok(Vec::new())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Why an identity could not be read under `dir`: the volume problem, or a failed lookup.
    pub(super) fn identity_hint(&self, dir: &Path) -> String {
        match self.volume_problem(dir) {
            Some(problem) => problem.message,
            None => {
                "the identity lookup failed; the next write tries again (on Windows the GOAT 2 \
                     data folder must be on a local NTFS or ReFS drive, set by GOAT2_DATA_DIR or \
                     goat2-host --data-dir)"
                    .into()
            }
        }
    }

    /// The write gate's refusal: the hot log's identity could not be read (on an unsupported volume,
    /// or a failed lookup), so nothing was written. Not a quarantine: a later write tries again.
    pub(super) fn identity_refusal(&self, id: &ThreadId, dir: &Path) -> StoreError {
        StoreError::CorruptLog {
            thread: id.to_string(),
            detail: format!("{LOG_IDENTITY_UNAVAILABLE}: {}", self.identity_hint(dir)),
        }
    }

    /// Every thread write is refused while the store is open read-only (coordinator decision 1).
    pub(super) fn read_only_refusal(&self, id: &ThreadId) -> Result<()> {
        match &self.read_only {
            Some(problem) => Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail: format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message),
            }),
            None => Ok(()),
        }
    }

    /// V: refuse before anything is staged or written when the store is read-only or the data
    /// folder's volume is unsupported now.
    pub(super) fn volume_refusal(&self, id: &ThreadId) -> Result<()> {
        self.read_only_refusal(id)?;
        match self.volume_problem(&self.threads_dir()) {
            Some(problem) => Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail: format!("{LOG_IDENTITY_UNAVAILABLE}: {}", problem.message),
            }),
            None => Ok(()),
        }
    }

    /// The identity of an open handle (honours the injected faults).
    pub(super) fn handle_identity(&self, file: &File, path: &Path) -> Option<FileId> {
        let meta = file.metadata().ok()?;
        self.file_identity(file, &meta, path)
    }

    /// Startup settlement through the write gate. A refused write (identity unavailable) leaves the
    /// thread as it is and reports it, instead of failing the whole open.
    pub(super) fn settle(
        &self,
        slot: &mut Slot,
        events: Vec<LogEvent>,
        report: &mut StartupReport,
    ) -> Result<bool> {
        match self.append_locked(slot, events) {
            Ok(_) => Ok(true),
            Err(e) if is_refusal(&e) => {
                self.leave_unsettled(slot, &e, report);
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// The first use of the thread checks and settles it.
    fn leave_unsettled(&self, slot: &mut Slot, refused: &StoreError, report: &mut StartupReport) {
        slot.health = Health::Unverified;
        slot.unsettled = true;
        report.leave(
            &slot.id,
            format!("not settled: {}", refusal_detail(refused)),
        );
    }

    /// Verify the log tail through the write gate (H). The handle is opened without truncating, and
    /// its identity is read and compared with `expected` (the identity recorded for the thread, or
    /// the baseline the caller just checked) before the tail is read or repaired. Repairs run on
    /// that same handle and only when its identity was read: a read-only store leaves a needed
    /// repair undone ([log::Tail::pending]); an unreadable identity refuses it (nothing written).
    pub(super) fn verify_tail_checked(
        &self,
        id: &ThreadId,
        path: &Path,
        expected: Option<FileId>,
    ) -> Result<CheckedTail> {
        let writable = self.read_only.is_none();
        let file = log::open_for_verify(path, writable).map_err(|e| tail_error(id, e))?;
        // Fail closed (review R1 P1-3): on a writable store a handle whose identity cannot be read
        // drives nothing (no repair, fold, cache or row). Only a read-only store, which writes
        // nothing, reads a log without its identity.
        let identity = if writable {
            match self.handle_identity(&file, path) {
                Some(identity) => Some(identity),
                None => return Err(self.identity_refusal(id, path.parent().unwrap_or(path))),
            }
        } else {
            None
        };
        if let (Some(before), Some(now)) = (expected, identity)
            && before != now
        {
            return Err(StoreError::CorruptLog {
                thread: id.to_string(),
                detail: REPLACED_OUTSIDE.into(),
            });
        }
        let tail = log::verify_tail(&file, path, self.opts.fsync, identity.is_some())
            .map_err(|e| tail_error(id, e))?;
        if writable && tail.pending.is_some() {
            return Err(self.identity_refusal(id, path.parent().unwrap_or(path)));
        }
        Ok(CheckedTail {
            file,
            identity,
            tail,
        })
    }

    /// Rewrite the hot log from `src`, whose identity `src_id` the caller checked, through the write
    /// gate: the new file's identity is read on its own handle (a unique `create_new` partial)
    /// before a byte is written, and `goat.jsonl` is checked against `src_id` again immediately
    /// before the rename. That last check narrows but does not close the window against a process
    /// of the same user swapping the file in the same instant (lane doc, "Narrowed guarantee").
    /// Returns the new length and the new file's identity (a rename keeps it).
    // discipline-allow: suppression-reason The checked source identity and cut bounds are separate inputs to the write gate.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn rewrite_hot_checked(
        &self,
        id: &ThreadId,
        dir: &Path,
        src: File,
        src_id: FileId,
        header_end: u64,
        cut: u64,
    ) -> Result<(u64, FileId)> {
        let path = dir.join(LOG_FILE);
        let refused: std::cell::RefCell<Option<StoreError>> = std::cell::RefCell::new(None);
        let new_id: std::cell::Cell<Option<FileId>> = std::cell::Cell::new(None);
        let result = segment::rewrite_hot(
            dir,
            src,
            header_end,
            cut,
            self.opts.fsync,
            &mut |file, partial| {
                new_id.set(self.handle_identity(file, partial));
                if new_id.get().is_none() {
                    *refused.borrow_mut() = Some(self.identity_refusal(id, dir));
                    return Err(std::io::Error::other("write gate refused the new hot log"));
                }
                Ok(())
            },
            &mut || {
                let now = File::open(&path)
                    .ok()
                    .and_then(|f| self.handle_identity(&f, &path));
                match now {
                    Some(now) if now == src_id => Ok(()),
                    Some(_) => {
                        *refused.borrow_mut() = Some(StoreError::CorruptLog {
                            thread: id.to_string(),
                            detail: REPLACED_OUTSIDE.into(),
                        });
                        Err(std::io::Error::other("goat.jsonl was replaced"))
                    }
                    None => {
                        *refused.borrow_mut() = Some(self.identity_refusal(id, dir));
                        Err(std::io::Error::other("write gate refused the swap"))
                    }
                }
            },
        );
        match result {
            Ok(len) => match new_id.get() {
                Some(identity) => Ok((len, identity)),
                None => Err(self.identity_refusal(id, dir)),
            },
            Err(e) => Err(refused.into_inner().unwrap_or_else(|| e.into())),
        }
    }

    /// Open a log for reading (honours injected read faults).
    pub(super) fn open_log_read(&self, path: &Path) -> std::io::Result<File> {
        if self.faults().fail_log_reads {
            return Err(injected("log read"));
        }
        log::open_read(path)
    }

    pub(super) fn sync_file(&self, file: &File) -> std::io::Result<()> {
        if self.faults().fail_log_syncs {
            return Err(injected("log sync"));
        }
        self.sync_group.sync(file)
    }
}

/// Maximum combined decompressed bytes retained in the bounded LRU segment snapshot cache
/// (fits a default 64 MiB compacted segment plus its line-offset table after `shrink_to_fit`).
const SEGMENT_CACHE_MAX_BYTES: usize = 76 * 1024 * 1024;
const SEGMENT_CACHE_MAX_ENTRIES: usize = 8;
/// Short idle TTL so purged or deleted segments never stay pinned in process-global memory.
const SEGMENT_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
struct SegmentCacheKey {
    path: PathBuf,
    first: u64,
    last: u64,
    file_len: u64,
    modified: Option<std::time::SystemTime>,
    /// OS-stable file identity (Unix `(dev, ino)`, Windows NTFS `(volume_serial, file_index)`).
    file_id: Option<FileId>,
    #[cfg(unix)]
    ctime: (i64, i64),
    /// First and last 16 bytes of the compressed `.jsonl.zst` file (includes zstd header and
    /// trailing XXH64 content checksum so equal-length in-place rewrites never collide).
    head: [u8; 16],
    tail: [u8; 16],
}

pub(super) struct SegmentSnapshot {
    data: Vec<u8>,
    ends: Vec<usize>,
}

impl SegmentSnapshot {
    pub(super) fn line(&self, idx: usize) -> &[u8] {
        let start = if idx == 0 { 0 } else { self.ends[idx - 1] };
        &self.data[start..self.ends[idx]]
    }

    pub(super) fn len(&self) -> usize {
        self.ends.len()
    }

    fn approx_bytes(&self) -> usize {
        self.data.capacity() + self.ends.capacity() * std::mem::size_of::<usize>()
    }
}

struct CacheEntry {
    key: SegmentCacheKey,
    snapshot: Arc<SegmentSnapshot>,
    bytes: usize,
    last_used: Instant,
}

#[derive(Default)]
struct SegmentCache {
    entries: std::collections::VecDeque<CacheEntry>,
    total_bytes: usize,
}

impl SegmentCache {
    fn evict_expired(&mut self, now: Instant, prune_missing: bool) {
        let mut kept = std::collections::VecDeque::with_capacity(self.entries.len());
        let mut total = 0usize;
        for entry in self.entries.drain(..) {
            let fresh = now.saturating_duration_since(entry.last_used) <= SEGMENT_CACHE_TTL;
            if fresh && (!prune_missing || entry.key.path.exists()) {
                total += entry.bytes;
                kept.push_back(entry);
            }
        }
        self.entries = kept;
        self.total_bytes = total;
    }

    fn evict_path(&mut self, path: &Path) {
        let mut idx = 0;
        while idx < self.entries.len() {
            if self.entries[idx].key.path == path
                && let Some(removed) = self.entries.remove(idx)
            {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                continue;
            }
            idx += 1;
        }
    }

    fn evict_prefix(&mut self, root: &Path) {
        let mut idx = 0;
        while idx < self.entries.len() {
            if self.entries[idx].key.path.starts_with(root)
                && let Some(removed) = self.entries.remove(idx)
            {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                continue;
            }
            idx += 1;
        }
    }

    fn get(&mut self, key: &SegmentCacheKey) -> Option<Arc<SegmentSnapshot>> {
        let now = Instant::now();
        self.evict_expired(now, false);
        if let Some(pos) = self.entries.iter().position(|e| e.key == *key) {
            let mut entry = self.entries.remove(pos)?;
            entry.last_used = now;
            let snapshot = Arc::clone(&entry.snapshot);
            self.entries.push_back(entry);
            return Some(snapshot);
        }
        // Any stale cached snapshot for the same path (e.g. rewritten by connector_purge) goes immediately.
        self.evict_path(&key.path);
        None
    }

    fn insert(&mut self, key: SegmentCacheKey, snapshot: Arc<SegmentSnapshot>) {
        let now = Instant::now();
        self.evict_expired(now, true);
        let bytes = snapshot.approx_bytes();
        if bytes > SEGMENT_CACHE_MAX_BYTES {
            self.evict_path(&key.path);
            return;
        }
        self.evict_path(&key.path);
        while (self.total_bytes + bytes > SEGMENT_CACHE_MAX_BYTES
            || self.entries.len() >= SEGMENT_CACHE_MAX_ENTRIES)
            && let Some(evicted) = self.entries.pop_front()
        {
            self.total_bytes = self.total_bytes.saturating_sub(evicted.bytes);
        }
        self.total_bytes += bytes;
        self.entries.push_back(CacheEntry {
            key,
            snapshot,
            bytes,
            last_used: now,
        });
    }
}

static SEGMENT_CACHE: std::sync::OnceLock<Mutex<SegmentCache>> = std::sync::OnceLock::new();

fn segment_cache() -> &'static Mutex<SegmentCache> {
    SEGMENT_CACHE.get_or_init(|| Mutex::new(SegmentCache::default()))
}

fn evict_segment_cache_prefix(root: &Path) {
    if let Some(cache) = SEGMENT_CACHE.get() {
        lock(cache).evict_prefix(root);
    }
}

fn segment_cache_key(seg: &segment::Segment) -> std::io::Result<SegmentCacheKey> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match File::open(&seg.path) {
        Ok(f) => f,
        Err(e) => {
            if let Some(cache) = SEGMENT_CACHE.get() {
                lock(cache).evict_path(&seg.path);
            }
            return Err(e);
        }
    };
    let meta = file.metadata()?;
    let file_len = meta.len();
    let mut head = [0u8; 16];
    let head_n = (file_len as usize).min(head.len());
    if head_n > 0 {
        file.read_exact(&mut head[..head_n])?;
    }
    let mut tail = [0u8; 16];
    let tail_n = (file_len as usize).min(tail.len());
    if tail_n > 0 {
        file.seek(SeekFrom::Start(file_len - tail_n as u64))?;
        file.read_exact(&mut tail[..tail_n])?;
    }
    let fid = file_id(&file, &meta, &seg.path);
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(SegmentCacheKey {
        path: seg.path.clone(),
        first: seg.first,
        last: seg.last,
        file_len,
        modified: meta.modified().ok(),
        file_id: fid,
        #[cfg(unix)]
        ctime: (meta.ctime(), meta.ctime_nsec()),
        head,
        tail,
    })
}

pub(super) enum LoadedSegment {
    Snapshot(Arc<SegmentSnapshot>),
    TooLarge,
}

/// Loads a sealed `.jsonl.zst` segment in a single decompression pass and caches its raw line
/// snapshot under a handle-verified key (file identity + size + mtime + zstd header/XXH64 tail)
/// with a short idle TTL so multi-page backward/forward reads avoid O(P^2) re-decompression while
/// staying strictly memory-bounded and immune to stale reads after rewrites or deletions.
pub(super) fn load_segment_snapshot(
    id_text: &str,
    seg: &segment::Segment,
) -> Result<LoadedSegment> {
    let key = segment_cache_key(seg)?;
    if let Some(hit) = lock(segment_cache()).get(&key) {
        return Ok(LoadedSegment::Snapshot(hit));
    }
    let max_records = seg.last.saturating_sub(seg.first).saturating_add(1);
    let seg_total_cap = segment_read_decompressed_cap(seg.first, seg.last);
    let segment_error = |detail: String| StoreError::CorruptLog {
        thread: id_text.to_owned(),
        detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
    };
    let mut data = Vec::new();
    let mut ends = Vec::new();
    let mut seen_lines = 0u64;
    let mut too_large = false;
    segment::for_each_line_bounded(
        seg,
        Some(MAX_RECOVERY_LINE_BYTES),
        seg_total_cap,
        segment_error,
        |raw| -> Result<bool> {
            seen_lines += 1;
            if seen_lines > max_records {
                return Err(segment_error(
                    "segment has more lines than declared range".into(),
                ));
            }
            let next_bytes = data
                .len()
                .saturating_add(raw.len())
                .saturating_add((ends.len() + 1).saturating_mul(std::mem::size_of::<usize>()));
            if next_bytes > SEGMENT_CACHE_MAX_BYTES {
                too_large = true;
                return Ok(false);
            }
            data.extend_from_slice(raw);
            ends.push(data.len());
            Ok(true)
        },
    )?;
    if too_large {
        return Ok(LoadedSegment::TooLarge);
    }
    if seen_lines < max_records {
        return Err(segment_error(format!(
            "ends at seq {} instead of {}",
            seg.first.saturating_add(seen_lines).saturating_sub(1),
            seg.last
        )));
    }
    // Trim spare Vec growth capacity (e.g., 64 MiB -> 128 MiB doubling) before accounting/caching.
    data.shrink_to_fit();
    ends.shrink_to_fit();
    let snapshot = Arc::new(SegmentSnapshot { data, ends });
    // Close TOCTOU: cache only if the segment on disk still matches the pre-read fingerprint.
    if segment_cache_key(seg).ok().as_ref() == Some(&key) {
        lock(segment_cache()).insert(key, Arc::clone(&snapshot));
    }
    Ok(LoadedSegment::Snapshot(snapshot))
}
