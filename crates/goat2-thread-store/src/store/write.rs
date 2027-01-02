//! The locked append path, log writers, flush and close.

use super::*;

const MAY_STILL_RUN: &str = "a cancelled message is still in the queue and may still run";

/// The inputs a batch cancels, when it does nothing else. Cancellations written together with
/// another change (archiving a thread) fail with it: a part of that command is never kept.
pub(super) fn only_cancels(events: &[LogEvent]) -> Vec<InputId> {
    let cancelled = |event: &LogEvent| match event {
        LogEvent::InputChanged(e) if e.cancelled == Some(true) => Some(e.input_id.clone()),
        _ => None,
    };
    let ids: Option<Vec<InputId>> = events.iter().map(cancelled).collect();
    ids.unwrap_or_default()
}

impl Slot {
    pub(super) fn forget_settled_cancels(&mut self) {
        let queued = &self.fold.queued_inputs;
        self.unconfirmed_cancels
            .retain(|id| queued.iter().any(|q| &q.input_id == id));
    }
}

impl Store {
    pub(super) fn append_locked(&self, slot: &mut Slot, events: Vec<LogEvent>) -> Result<Appended> {
        self.append_locked_at(slot, events, None)
    }

    /// [Self::append_locked] with every line at `at` (already normalized by `line_time`)
    /// instead of the current time.
    pub(super) fn append_locked_at(
        &self,
        slot: &mut Slot,
        events: Vec<LogEvent>,
        at: Option<String>,
    ) -> Result<Appended> {
        let cancels = only_cancels(&events);
        let written = self.write_batch(slot, events, at);
        match &written {
            Ok(_) => slot.forget_settled_cancels(),
            // Refused before anything was tried: the caller's mistake, not a lost cancellation.
            Err(e) if e.is_refused_write() => {}
            Err(e) => self.keep_cancels(slot, cancels, e),
        }
        written
    }

    /// Remember cancellations that were not written, and keep the thread out of use for them.
    pub(super) fn keep_cancels(&self, slot: &mut Slot, cancels: Vec<InputId>, why: &StoreError) {
        for id in cancels {
            if !slot.unconfirmed_cancels.contains(&id) {
                slot.unconfirmed_cancels.push(id);
            }
        }
        self.lock_unconfirmed(slot, why);
    }

    /// While a cancellation is not written, the message it is about could still run: the thread
    /// takes no writes, and says so, until [Store::recover_thread] wrote it. A thread whose tail was
    /// not checked keeps that state (its length is not known yet): its first use settles it.
    pub(super) fn lock_unconfirmed(&self, slot: &mut Slot, why: &StoreError) {
        if slot.unconfirmed_cancels.is_empty()
            || self.read_only.is_some()
            || !matches!(slot.health, Health::Ready | Health::Poisoned(_))
        {
            return;
        }
        let why = match why {
            StoreError::Poisoned { detail, .. } => detail.clone(),
            other => other.to_string(),
        };
        slot.health = Health::Poisoned(if why.contains(MAY_STILL_RUN) {
            why
        } else {
            format!("{why}; {MAY_STILL_RUN}")
        });
        self.want_flush();
    }

    fn write_batch(
        &self,
        slot: &mut Slot,
        events: Vec<LogEvent>,
        at: Option<String>,
    ) -> Result<Appended> {
        let mut card = slot.card.clone();
        let mut fold_state = slot.fold.clone();
        let old_status = card.status.clone();
        let mut lines: Vec<LogLine> = Vec::new();
        let mut pending_blobs: Vec<(usize, String, blob::ItemBlobs)> = Vec::new();
        let mut finished = false;
        let at = match at {
            Some(at) => at,
            None => now_rfc3339()?,
        };
        for mut event in events {
            let blobs = self.validate(slot, &card, &fold_state, &mut event)?;
            if let LogEvent::ItemCompleted(item) = &event {
                pending_blobs.push((lines.len(), item.item.id.to_string(), blobs));
            } else {
                blob::fit_event(&mut event)?;
            }
            let is_finish = matches!(event, LogEvent::RunFinished(_));
            let line = LogLine::new(card.applied_seq + 1, at.clone(), event);
            fold::apply(&mut card, &mut fold_state, &line);
            lines.push(line);
            if is_finish && WRITE_CHECKPOINTS {
                let seq = card.applied_seq + 1;
                let mut snapshot = card.clone();
                strip_wire_only(&mut snapshot);
                snapshot.applied_seq = seq;
                snapshot.updated_at = at.clone();
                let line = LogLine::new(
                    seq,
                    at.clone(),
                    LogEvent::Checkpoint(Box::new(Checkpoint {
                        card: snapshot,
                        fold: fold_state.clone(),
                    })),
                );
                fold::apply(&mut card, &mut fold_state, &line);
                lines.push(line);
                finished = true;
            }
        }
        if lines.is_empty() {
            return Ok(Appended {
                lines,
                card: self.with_counts(slot.card.clone()),
                fold: slot.fold.clone(),
            });
        }
        // The write gate first (H): the hot log's identity is checked on its append handle before
        // anything is written, the dirty mark and the blobs included. The mark still comes before
        // any log byte.
        if let Err(e) = self.writer(slot) {
            self.drop_writer(slot);
            return Err(quarantine(slot, e));
        }
        // Dirty mark and per-thread boot sequence bound before the log changes.
        if !slot.durable_dirty || (!slot.recorded_boot_bound && slot.boot_applied_seq > 0) {
            let mut shared = lock(&self.shared);
            if !slot.durable_dirty {
                shared.index.mark(slot.id.as_str(), true, false)?;
                slot.durable_dirty = true;
            }
            if !slot.recorded_boot_bound && slot.boot_applied_seq > 0 {
                let run_seq = shared.event_log.current_run_seq();
                if self.read_only.is_none() {
                    shared.index.persist_thread_mutation_bound(
                        slot.id.as_str(),
                        run_seq,
                        slot.boot_applied_seq,
                    )?;
                }
                shared
                    .event_log
                    .note_thread_mutation_bound(slot.id.as_str(), slot.boot_applied_seq);
                slot.recorded_boot_bound = true;
            }
        }
        // Blobs before the lines that point at them.
        for (i, name, blobs) in pending_blobs {
            let write = |text: Option<String>| {
                text.map(|t| blob::write_blob(&slot.dir, &name, t.as_bytes(), self.opts.fsync))
                    .transpose()
            };
            let (blob, full_item) = (write(blobs.blob)?, write(blobs.full_item)?);
            if let LogEvent::ItemCompleted(item) = &mut lines[i].event {
                // An item can come with its blobs already in place.
                item.blob = blob.or(item.blob.take());
                item.full_item = full_item.or(item.full_item.take());
            }
        }
        let mut bytes = Vec::new();
        let mut checkpoint_at = None;
        let mut checkpoint_bytes = 0u64;
        for line in &lines {
            let encoded = line::encode(line)?;
            if matches!(line.event, LogEvent::Checkpoint(_)) {
                checkpoint_at = Some((line.seq, slot.len + bytes.len() as u64));
                checkpoint_bytes += encoded.len() as u64;
            }
            bytes.extend_from_slice(&encoded);
        }
        // Every batch is synced before it is published or returned. A reader's cursor must never
        // pass lines a power loss could drop: startup settlement would reuse those seqs under the
        // same epoch, and the reader would resume with no reset. A failure poisons the thread and
        // nothing is published.
        if let Err(e) = self.write_log(slot, &bytes) {
            self.drop_writer(slot);
            // A log found replaced before anything was written is quarantined like one a read
            // found; any other failure leaves the write's outcome uncertain.
            if let StoreError::CorruptLog { detail, .. } = &e
                && detail == REPLACED_OUTSIDE
            {
                return Err(quarantine(slot, e));
            }
            // A handle refused because its identity could not be read wrote nothing: the outcome
            // is certain (not written) and the next append tries again.
            if let StoreError::CorruptLog { detail, .. } = &e
                && detail.starts_with(LOG_IDENTITY_UNAVAILABLE)
            {
                return Err(e);
            }
            slot.health = Health::Poisoned(e.to_string());
            // The poisoned thread is reported by every flush from now on.
            self.want_flush();
            return Err(e);
        }
        if checkpoint_at.is_some() {
            slot.last_checkpoint = checkpoint_at;
        }
        slot.hot_checkpoint_bytes = slot.hot_checkpoint_bytes.saturating_add(checkpoint_bytes);
        // Card writes go through outside a run, on a status change and at run end; in a run they
        // are batched until `flush`.
        let write_through =
            fold_state.active_run_id.is_none() || old_status != card.status || finished;
        // A visible user notification is always announced, even when its text repeats the excerpt the
        // run's answer set: channel outbounds post a bot thread's replies on its card changes.
        let notified = lines.iter().any(|l| {
            matches!(l.event, LogEvent::UserNotified(_))
                && crate::rollups::is_news_for(l, card.kind == ThreadKind::Bot)
        });
        let card_changed = notified || {
            let mut a = card.clone();
            a.card_seq = slot.card.card_seq;
            a.applied_seq = slot.card.applied_seq;
            a.updated_at = slot.card.updated_at.clone();
            a != slot.card
        };
        slot.card = card;
        slot.fold = fold_state;
        let staged_steps: Vec<_> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::ItemCompleted(completed) => {
                    index::step_retention::classify_completed_step(
                        slot.id.as_str(),
                        line.seq,
                        &line.at,
                        completed,
                    )
                }
                _ => None,
            })
            .collect();
        {
            let slot = &mut *slot;
            let mut shared = lock(&self.shared);
            if !staged_steps.is_empty() {
                shared.index.stage_steps(staged_steps);
            }
            // One lock hold: a group read sees the news and the card together or neither.
            shared.cards.rollups.note_lines(slot.id.as_str(), &lines);
            shared.put(&mut slot.card, &slot.fold, card_changed);
        }
        if write_through {
            // The log is the source; a failed cache write keeps the row dirty and is retried.
            if let Err(e) = self.write_cache(slot) {
                slot.stale = true;
                slot.cache_error = Some(e.to_string());
            }
        } else {
            slot.stale = true;
        }
        // The batched card or the index row waits for the next flush.
        self.want_flush();
        let update = ThreadUpdate {
            lines: lines.clone(),
        };
        slot.subs.retain(|tx| tx.try_send(update.clone()).is_ok());
        Ok(Appended {
            lines,
            card: slot.card.clone(),
            fold: slot.fold.clone(),
        })
    }

    /// Append `bytes` and make them durable (group commit on Apple, see `syncgroup`). The slot's
    /// length moves only once they are: after a failure it still ends at the last line anyone
    /// was told about, where [Store::recover_thread] cuts the file.
    pub(super) fn write_log(&self, slot: &mut Slot, bytes: &[u8]) -> Result<()> {
        let writer = self.writer(slot)?;
        (&*writer).write_all(bytes)?;
        if self.opts.fsync {
            self.sync_file(&writer)?;
        }
        slot.len += bytes.len() as u64;
        slot.synced_len = slot.len;
        Ok(())
    }

    /// The slot's append handle: the open one, or a new one checked against what the store wrote
    /// (length `slot.len`, and the same file as before by [file_id]). A file that does not match
    /// was replaced or truncated outside the store: CorruptLog, and nothing is appended to it.
    /// Fails closed: a handle whose identity cannot be read is refused (nothing appended, the
    /// recorded identity kept), and so is every handle of a read-only store.
    ///
    /// The identity is never taken from the append handle itself: it is recorded by the step that
    /// checked the file (create, the tail check, a restore, the compaction swap). A slot with no
    /// identity yet (its tail check could not read one) is checked again first; while no identity
    /// can be read, nothing is written.
    pub(super) fn writer(&self, slot: &mut Slot) -> Result<Arc<File>> {
        self.read_only_refusal(&slot.id)?;
        let key = (slot.log_key, slot.log_gen);
        if let Some(file) = lock(&self.writers).get(key) {
            return Ok(file);
        }
        if slot.log_file_id.is_none() && matches!(slot.health, Health::Ready) {
            let mut scratch = StartupReport::empty();
            self.verify_and_refold(slot, &mut scratch)?;
        }
        let Some(expected) = slot.log_file_id else {
            return Err(self.identity_refusal(&slot.id, &slot.dir));
        };
        let path = slot.log_path();
        let file = log::open_append(&path)?;
        let meta = file.metadata()?;
        let Some(id) = self.file_identity(&file, &meta, &path) else {
            return Err(StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail: format!(
                    "{LOG_IDENTITY_UNAVAILABLE}: {}",
                    self.identity_hint(&slot.dir)
                ),
            });
        };
        if meta.len() != slot.len || id != expected {
            return Err(StoreError::CorruptLog {
                thread: slot.id.to_string(),
                detail: REPLACED_OUTSIDE.into(),
            });
        }
        let file = Arc::new(file);
        lock(&self.writers).insert(key, file.clone());
        Ok(file)
    }

    /// Never use the slot's append handle again (and close it now).
    pub(super) fn drop_writer(&self, slot: &mut Slot) {
        slot.log_gen += 1;
        lock(&self.writers).forget(slot.log_key);
    }

    /// Write batched in-run card.json / index rows. The host calls this on a timer.
    pub fn flush(&self) -> Result<()> {
        let slots: Vec<_> = self
            .slots
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect();
        let mut first_error = None;
        let mut wrote = false;
        for slot in slots {
            let mut slot = lock(&slot);
            let result = match &slot.health {
                Health::Ready if slot.stale => {
                    wrote = true;
                    self.persist(&mut slot)
                }
                // A thread whose last write failed has an uncertain outcome: keep reporting it until
                // the store is reopened and the tail is checked.
                Health::Poisoned(detail) => Err(StoreError::Poisoned {
                    thread: slot.id.to_string(),
                    detail: detail.clone(),
                }),
                _ => Ok(()),
            };
            if let Err(e) = result
                && first_error.is_none()
            {
                first_error = Some(e);
            }
            // A cache write that failed again, or a poisoned thread, is retried by the next flush.
            if slot.stale || matches!(slot.health, Health::Poisoned(_)) {
                self.want_flush();
            }
        }
        self.persist_rollups();
        // A read-only store's index is never maintained (it is read as it is, or lives in memory).
        if self.read_only.is_none() {
            if wrote {
                lock(&self.shared).index.maybe_maintain();
            } else {
                self.idle_index_reclaim();
            }
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Idle freelist reclaim when this flush had nothing to write: runs duty-cycled incremental
    /// vacuum one measured batch per lock hold and sleeps `3x` batch duration outside `self.shared`
    /// so card reads/writes never stall behind vacuum rest periods.
    fn idle_index_reclaim(&self) {
        let cfg = crate::sqlite_space::DutyCycledVacuumConfig {
            batch_pages: crate::sqlite_space::RECLAIM_BATCH_SIZE,
            max_batches: 64,
            max_duration: std::time::Duration::from_millis(20),
            rest_multiplier: crate::sqlite_space::DUTY_VACUUM_REST_MULTIPLIER,
            max_rest: std::time::Duration::from_millis(10),
        };
        let started = std::time::Instant::now();
        let mut batches_run = 0u32;
        let mut completed = false;
        for _ in 0..cfg.max_batches {
            if started.elapsed() >= cfg.max_duration {
                break;
            }
            let step = lock(&self.shared)
                .index
                .idle_reclaim_step(cfg.batch_pages);
            if step.done {
                completed = step.completed;
                break;
            }
            batches_run = batches_run.saturating_add(1);
            let rest = step
                .elapsed
                .saturating_mul(cfg.rest_multiplier)
                .min(cfg.max_rest);
            let remaining = cfg.max_duration.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                break;
            }
            if !rest.is_zero() {
                std::thread::sleep(rest.min(remaining));
            }
        }
        if !completed && batches_run > 0 {
            self.want_flush();
        }
    }

    /// Drain pending writes (stale cards, rollups, staged step rows, and WAL checkpoint) within
    /// `budget` (default [`SHUTDOWN_DRAIN_BUDGET`] = 3 s) during host shutdown so completed
    /// answers flush cleanly before process exit.
    pub fn drain_writes(&self, budget: std::time::Duration) -> DrainReport {
        let started = std::time::Instant::now();
        let deadline = started + budget;
        let mut flushed_slots = 0usize;
        let mut remaining_stale;
        loop {
            let slots: Vec<_> = self
                .slots
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .cloned()
                .collect();
            let mut stale_this_pass = 0usize;
            for (idx, slot) in slots.iter().enumerate() {
                if std::time::Instant::now() >= deadline {
                    stale_this_pass += slots.len() - idx;
                    break;
                }
                match slot.try_lock() {
                    Ok(mut guard) => {
                        if matches!(guard.health, Health::Ready) && guard.stale {
                            if self.persist(&mut guard).is_ok() {
                                flushed_slots += 1;
                            } else {
                                stale_this_pass += 1;
                            }
                        }
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        stale_this_pass += 1;
                    }
                    Err(std::sync::TryLockError::Poisoned(e)) => {
                        let mut guard = e.into_inner();
                        if matches!(guard.health, Health::Ready) && guard.stale {
                            if self.persist(&mut guard).is_ok() {
                                flushed_slots += 1;
                            } else {
                                stale_this_pass += 1;
                            }
                        }
                    }
                }
            }
            if std::time::Instant::now() < deadline {
                self.persist_rollups();
            }
            remaining_stale = stale_this_pass;
            if remaining_stale == 0 || std::time::Instant::now() >= deadline {
                break;
            }
            let wait = std::time::Duration::from_millis(5)
                .min(deadline.saturating_duration_since(std::time::Instant::now()));
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
        let wal_checkpointed = if self.read_only.is_none() && std::time::Instant::now() < deadline {
            let shared = lock(&self.shared);
            let _ = shared.index.maintain();
            shared.index.truncate_wal_if_idle()
        } else {
            false
        };
        DrainReport {
            flushed_slots,
            remaining_stale,
            wal_checkpointed,
            completed_in_budget: remaining_stale == 0 && started.elapsed() <= budget,
        }
    }

    /// Flush and release the store.
    pub fn close(self) -> Result<()> {
        self.cleanly_closed
            .store(true, std::sync::atomic::Ordering::Release);
        let flushed = self.flush();
        if self.read_only.is_none() {
            let shared = lock(&self.shared);
            let _ = shared.index.maintain();
            if flushed.is_ok() && index::os_boot_id().is_some() {
                let _ = shared
                    .index
                    .set_meta_durable(index::META_UNCLEAN_BOOT_ID, "");
            }
        }
        flushed
    }
}

/// Default write-pipeline drain budget reserved during host shutdown (3 seconds).
pub const SHUTDOWN_DRAIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// Summary of a [`Store::drain_writes`] pass during shutdown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrainReport {
    pub flushed_slots: usize,
    pub remaining_stale: usize,
    pub wal_checkpointed: bool,
    pub completed_in_budget: bool,
}
