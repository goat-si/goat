use super::*;

fn normalize_loaded_card(mut card: ThreadCard) -> ThreadCard {
    let aside_style = card
        .engine_ref
        .as_ref()
        .is_some_and(|r| r.driver == goat2_contracts::EngineDriver::Aside)
        || card
            .engine
            .provider_instance_id
            .as_str()
            .eq_ignore_ascii_case("aside");
    goat2_engine_api::service_tier_policy::normalize_saved_model_selection(
        &mut card.engine.model_selection,
        aside_style,
    );
    card
}

impl ThreadStore for LaneAStore {
    fn recover_thread(&self, id: &ThreadId) -> StoreResult<RecoveredThread> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let recovered = self.store.recover_thread(id)?;
        Ok(RecoveredThread {
            settled: recovered.settled.map(|out| Appended {
                lines: out.lines,
                card: normalize_loaded_card(out.card),
                fold: out.fold,
            }),
            new_epoch: recovered.new_epoch,
        })
    }
    fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.store
            .append_recovery_decided(id, boundary, build)
            .map(|out| {
                out.map(|result| Appended {
                    lines: result.lines,
                    card: result.card,
                    fold: result.fold,
                })
            })
    }
    fn recovery_boundary(&self, id: &ThreadId) -> StoreResult<ThreadCursor> {
        self.store.recovery_boundary(id)
    }
    fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &ThreadCursor,
    ) -> StoreResult<(ThreadCursor, Vec<Vec<u8>>)> {
        self.store.recovery_scan(id, lower)
    }
    fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        let result = self.store.append_recovery_checked(id, boundary, events)?;
        Ok(Appended {
            lines: result.lines,
            card: result.card,
            fold: result.fold,
        })
    }
    fn index_epoch(&self) -> Epoch {
        self.store.index_epoch()
    }

    fn event_log_id(&self) -> Option<String> {
        Some(self.store.event_log_id())
    }

    fn holds_cursor(&self, sequence: u64, event_log_id: Option<&str>) -> bool {
        self.store.holds_cursor(sequence, event_log_id)
    }

    fn holds_thread_cursor(
        &self,
        id: &ThreadId,
        sequence: u64,
        event_log_id: Option<&str>,
    ) -> bool {
        self.store.holds_thread_cursor(id, sequence, event_log_id)
    }

    fn cards_after_with_event_log(
        &self,
        after: Option<&CardCursor>,
        event_log_id: Option<&str>,
    ) -> CardsAfter {
        let read = self.store.cards_after_with_event_log(after, event_log_id);
        CardsAfter {
            reset: read.reset,
            cards: read.cards,
            cursor: read.cursor,
        }
    }

    fn thread_lineage(&self, id: &ThreadId) -> Option<ThreadLineage> {
        self.store.thread_lineage(id)
    }

    fn prune_old_steps(
        &self,
        policy: &StepRetentionPolicy,
        now_ms: i64,
        max_batches: u32,
        stop: &dyn Fn() -> bool,
    ) -> StoreResult<StepRetentionReport> {
        self.store
            .prune_old_steps(policy, now_ms, max_batches, stop)
    }

    fn drain_write_pipeline(&self, budget: std::time::Duration) -> DrainReport {
        self.store.drain_writes(budget)
    }

    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let card = self.store.create_thread(Some(id.clone()), created)?;
        let lines = self.store.read(id, None)?.lines;
        let fold = self.store.fold(id)?.unwrap_or_default();
        Ok(Appended { lines, card, fold })
    }

    fn restore_from_staged_dir(
        &self,
        id: &ThreadId,
        staged_dir: &std::path::Path,
    ) -> StoreResult<ThreadCard> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.store.restore_thread_dir(id, staged_dir)
    }

    fn prepare_connector_purge(
        &self,
        id: &ThreadId,
        purge: &ConnectorPurge,
    ) -> StoreResult<(Vec<String>, goat2_thread_store::Asked)> {
        self.store.prepare_connector_purge(id, purge)
    }

    fn purge_connector_data(
        &self,
        id: &ThreadId,
        purge: &ConnectorPurge,
        files: &[String],
    ) -> StoreResult<ConnectorPurgeReport> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.store.purge_connector_data(id, purge, files)
    }

    fn scrub_after_purge(&self) -> StoreResult<bool> {
        self.store.scrub_card_index()
    }

    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.append_locked(id, events)
    }

    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        // A store error (a failed first-touch read) is returned, not taken for a change.
        if self.store.card(id)?.map(|c| card_cursor(&c)).as_ref() != Some(expected) {
            return Ok(None);
        }
        self.append_locked(id, events).map(Some)
    }

    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let card = self
            .store
            .card(id)?
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let events = build(&card);
        if events.is_empty() {
            return Ok(None);
        }
        self.append_locked(id, events).map(Some)
    }

    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.store
            .card(id)
            .ok()
            .flatten()
            .map(normalize_loaded_card)
    }

    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        self.store
            .card(id)
            .map(|opt| opt.map(normalize_loaded_card))
    }

    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.store.fold(id).ok().flatten()
    }

    fn card_and_fold(&self, id: &ThreadId) -> Option<(ThreadCard, Fold)> {
        self.store
            .card_and_fold(id)
            .ok()
            .flatten()
            .map(|(card, fold)| (normalize_loaded_card(card), fold))
    }

    fn fold_checked(&self, id: &ThreadId) -> StoreResult<Option<Fold>> {
        self.store.fold(id)
    }

    fn resend_blocked(&self, id: &ThreadId) -> bool {
        self.store
            .with_fold(id, goat2_host_kit::stranded_queue::resend_blocked_in)
            .is_ok_and(|blocked| blocked == Some(true))
    }

    fn cards(&self) -> Vec<ThreadCard> {
        self.store
            .cards_after(None)
            .cards
            .into_iter()
            .map(normalize_loaded_card)
            .collect()
    }

    fn card_count(&self) -> usize {
        self.store.card_count()
    }

    fn any_card(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> bool {
        self.store.any_card(pred)
    }

    fn cards_where(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> Vec<ThreadCard> {
        self.store
            .cards_where(pred)
            .into_iter()
            .map(normalize_loaded_card)
            .collect()
    }

    fn cards_by_ids(&self, ids: &[ThreadId]) -> Vec<ThreadCard> {
        self.store
            .cards_by_ids(ids)
            .into_iter()
            .map(normalize_loaded_card)
            .collect()
    }

    fn local_open_asks_count(&self) -> u32 {
        self.store.local_open_asks_count()
    }

    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        let read = self.store.cards_after(after);
        CardsAfter {
            reset: read.reset,
            cards: read.cards.into_iter().map(normalize_loaded_card).collect(),
            cursor: read.cursor,
        }
    }

    fn card_head(&self) -> u64 {
        self.store.card_head()
    }

    fn subscribe_cards(
        &self,
        after: Option<&CardCursor>,
    ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>) {
        let (read, rx) = self.store.subscribe_cards(after);
        (
            CardsAfter {
                reset: read.reset,
                cards: read.cards.into_iter().map(normalize_loaded_card).collect(),
                cursor: read.cursor,
            },
            rx,
        )
    }

    fn rollups(&self) -> Option<goat2_thread_store::Rollups<'_>> {
        Some(self.store.rollups())
    }

    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.delete_seq(id).1
    }

    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.store.delete_thread_seq(id)
    }

    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        self.card(id).map(|c| c.epoch)
    }

    fn thread_incarnation(&self, id: &ThreadId) -> Option<u64> {
        self.store.incarnation(id)
    }

    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.card(id).map(|c| c.applied_seq)
    }

    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        // An unreadable card answers "missing" here, as every read of this store does.
        if self.last_seq(id).is_none() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        self.store.read_after(id, after)
    }

    fn read_after_bounded_sized(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> StoreResult<Option<Vec<(LogLine, usize)>>> {
        if self.last_seq(id).is_none() {
            return Err(StoreError::ThreadMissing(id.to_string()));
        }
        self.store
            .read_after_bounded_sized(id, after, max_events, max_bytes)
    }

    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        let (lines, has_more, _) = self.read_page_cursor(id, before, limit)?;
        Ok((lines, has_more))
    }

    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        let head = self.last_seq(id).unwrap_or(0);
        let page = self.store.read_page(
            id,
            before.min(head + 1),
            limit.clamp(1, PAGE as usize) as u32,
        )?;
        Ok((page.lines, page.has_more, page.first_seq))
    }

    fn read_page_sized(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<SizedPageResult> {
        let head = self.last_seq(id).unwrap_or(0);
        let page = self.store.read_page_sized(
            id,
            before.min(head + 1),
            limit.clamp(1, PAGE as usize) as u32,
        )?;
        let lines = page.lines.into_iter().zip(page.line_bytes).collect();
        Ok((lines, page.has_more, page.first_seq))
    }

    fn find_in_thread(
        &self,
        id: &ThreadId,
        query: &str,
        upto_seq: Option<u64>,
        source_thread_id: Option<&ThreadId>,
        max_bytes: usize,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> StoreResult<goat2_thread_store::ThreadFindScan> {
        self.store
            .find_in_thread(id, query, upto_seq, source_thread_id, max_bytes, cancelled)
    }

    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.store.read_blob(id, blob)
    }

    fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> StoreResult<Vec<u8>> {
        self.store.read_blob_bounded(id, blob, max_bytes)
    }

    fn put_blob(&self, id: &ThreadId, name_hint: &str, bytes: &[u8]) -> StoreResult<BlobRef> {
        self.store.put_blob(id, name_hint, bytes)
    }

    fn with_thread_write_gate(
        &self,
        id: &ThreadId,
        write: &mut dyn FnMut(&Path),
    ) -> StoreResult<()> {
        self.store.with_thread_write_gate(id, |dir| write(dir))
    }

    fn write_refusal(&self) -> Option<String> {
        self.store.write_refusal()
    }

    fn with_thread_held(&self, id: &ThreadId, read: &mut dyn FnMut(&Path)) -> StoreResult<()> {
        self.store.with_thread_held(id, |dir| read(dir))
    }

    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.latest_line(id, |l| {
            matches!(l.event, LogEvent::Checkpoint(_)).then_some(l.seq)
        })
    }

    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
        self.latest_line(id, |l| match &l.event {
            LogEvent::RunStarted(started) => Some(started.run_id.clone()),
            _ => None,
        })
    }

    fn backfill_launched_by(
        &self,
        id: &ThreadId,
        launched_by: goat2_contracts::LaunchLineage,
    ) -> StoreResult<Option<ThreadCard>> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.store.backfill_launched_by(id, launched_by)
    }

    fn update_repository_metadata(
        &self,
        id: &ThreadId,
        repository_key: Option<String>,
        root_commit_sha: Option<String>,
        checkout: Option<goat2_contracts::CardCheckout>,
    ) -> StoreResult<bool> {
        let lock = self.write_lock(id);
        let _write = lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.store
            .update_repository_metadata(id, repository_key, root_commit_sha, checkout)
    }

    fn index_complete(&self) -> bool {
        self.store.index_complete()
    }

    fn card_status_counts(&self) -> CardStatusCounts {
        self.store.card_status_counts()
    }

    fn stop_background_work(&self) -> bool {
        // Reserve a 3 s write-pipeline drain inside host shutdown so completed answers flush
        // cleanly to card.json and cards.sqlite before compaction stops and the host exits.
        let drain = self.store.drain_writes(SHUTDOWN_DRAIN_BUDGET);
        if !drain.completed_in_budget {
            tracing::warn!(
                remaining_stale = drain.remaining_stale,
                flushed = drain.flushed_slots,
                "shutdown write-pipeline drain reached its 3 s budget with stale slots remaining"
            );
        }
        // A running compaction finishes (its swap must not be cut short); queued ones are
        // dropped and planned again at the thread's next checkpoint after a restart.
        let stopped = self
            .store
            .stop_background_compaction(std::time::Duration::from_secs(30));
        if !stopped {
            tracing::warn!("a thread compaction was still running when the host stopped");
        }
        stopped && drain.completed_in_budget
    }

    fn flush(&self) -> StoreResult<()> {
        self.store.flush()
    }

    fn set_flush_waker(&self, waker: StoreFlushWaker) -> bool {
        self.store.set_flush_waker(waker);
        true
    }

    fn cold_candidates(&self, policy: &ColdPolicy) -> Vec<ThreadId> {
        self.store.cold_candidates(policy)
    }

    // Lane A holds the thread's own lock while it seals and packs; appends of that thread wait
    // for it there, and other threads are not held up.
    fn compact_cold_thread(&self, id: &ThreadId, policy: &ColdPolicy) -> StoreResult<ColdReport> {
        self.store.compact_cold_thread(id, policy)
    }
}

#[cfg(test)]
mod legacy_tier_load_tests {
    use super::*;

    #[test]
    fn loaded_legacy_card_normalizes_disallowed_service_tier_for_guarded_model() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
        let id = ThreadId::new("legacy-astra");
        let created: ThreadCreated = serde_json::from_value(serde_json::json!({
            "kind": "user", "title": "Legacy", "followUpMode": "steer",
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {
                    "instanceId": "codex", "model": "gpt-6.3-astra",
                    "options": [
                        {"id": "serviceTier", "value": "priority"},
                        {"id": "fastMode", "value": true}
                    ]
                },
                "runtimeMode": "full-access", "cwd": "/tmp"
            }
        }))
        .unwrap();
        store.create(&id, created).unwrap();
        let loaded = store.card(&id).expect("loaded legacy card");
        assert!(
            goat2_engine_api::service_tier_policy::validate_model_selection(
                &loaded.engine.model_selection
            )
            .is_ok(),
            "loaded saved thread must be normalized to run turns safely"
        );
    }
}
