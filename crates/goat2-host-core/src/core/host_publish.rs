//! The write path: append, tool-output sealing, publish and live streams: [Host] methods moved out of `core/mod.rs` unchanged (PART_HOT W3 slice 8).

use super::*;
use goat2_contracts::PromptSuggestion;
use goat2_host_ports::core::queue_revision::{
    AsyncPublishOrders, events_touch_queue, run_blocking_with_deadline,
    spawn_debounced_revision_worker,
};
use goat2_host_ports::push::{dismiss::Settle, ring};

fn send_live_text(
    tx: &broadcast::Sender<ThreadLive>,
    item_id: ItemId,
    stream: u64,
    stream_kind: ContentStreamKind,
    emitted: Option<(u64, String)>,
) {
    if let Some((offset, text)) = emitted {
        let _ = tx.send(ThreadLive::Text {
            item_id,
            stream,
            offset,
            stream_kind,
            text,
        });
    }
}

#[derive(Default)]
pub(super) struct PublicationOrder {
    pub(super) threads: Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>,
    async_threads: AsyncPublishOrders,
    display_moves: Mutex<()>,
    queue_rev_notify: Arc<tokio::sync::Notify>,
    queue_rev_worker_started: std::sync::atomic::AtomicBool,
}

impl Host {
    /// Only moves take two publish locks. Always serialize moves first, then lock
    /// destination before source so a competing archive, mode change or delete
    /// cannot slip between the ancestry check and the single published append.
    pub(super) fn commit_display_parent(
        &self,
        id: &ThreadId,
        parent: Option<&ThreadId>,
        source_ceiling: Option<&goat2_contracts::RuntimeMode>,
        parent_ceiling: Option<&goat2_contracts::RuntimeMode>,
    ) -> Result<u64, crate::api::Refusal> {
        use crate::api::{Reason, Refusal, WsHost};
        use crate::thread_actions::display_parent;
        let moves = &self.inner.publish_order.display_moves;
        let _moving = goat2_thread_store::lock_off_async_workers(moves)
            .map_err(|_| Refusal::new(Reason::Internal, "Display order unavailable."))?;
        let store = &self.inner.store;
        if store.card(id).is_none() || parent.is_some_and(|p| store.card(p).is_none()) {
            return Err(display_parent::missing());
        }
        let machine = self.this_machine();
        let target = parent.filter(|p| *p != id).map(|p| self.publish_order(p));
        let _held = target
            .as_ref()
            .map(|lock| goat2_thread_store::lock_off_async_workers(lock))
            .transpose()
            .map_err(|_| Refusal::new(Reason::Internal, "Destination unavailable."))?;
        let mut outcome = Err(display_parent::missing());
        let written = self
            .append_decided(id, |card| {
                match display_parent::decide(
                    card,
                    parent,
                    source_ceiling,
                    parent_ceiling,
                    machine.as_ref().map(|m| m.node_id.as_str()),
                    |key| store.card(key),
                ) {
                    // Checked after the ancestor reads, under the write locks: a fenced call
                    // moves nothing after its deadline (#6312).
                    Ok(Some(_))
                        if goat2_host_ports::brain_deadline::call_brain_deadline_passed() =>
                    {
                        let ran_out = crate::core::commands::BRAIN_PERMIT_RAN_OUT;
                        outcome = Err(Refusal::new(Reason::BrainFenced, ran_out));
                    }
                    Ok(Some(change)) => return vec![LogEvent::ThreadChanged(Box::new(change))],
                    Ok(None) => outcome = Ok(card.applied_seq),
                    Err(error) => outcome = Err(error),
                }
                Vec::new()
            })
            .map_err(|error| Refusal::new(Reason::Internal, error.to_string()))?;
        written.map_or(outcome, |appended| Ok(appended.card.applied_seq))
    }

    /// Append and broadcast. Every log write goes through here.
    pub fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.append_with(id, events, None, true)
    }

    /// Async counterpart to [Self::append] that offloads hot redaction, tool-output sealing,
    /// store disk/SQLite I/O, and publication onto `tokio::task::spawn_blocking` while strictly
    /// preserving per-thread FIFO ordering and cancellation safety.
    pub async fn append_async(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.append_with_async(id, events, None, true).await
    }

    pub fn set_doorbell(
        &self,
        doorbell: crate::push::doorbell::Doorbell,
    ) -> Result<(), crate::push::doorbell::Doorbell> {
        self.inner.doorbell.set(doorbell)
    }

    pub fn doorbell(&self) -> Option<&crate::push::doorbell::Doorbell> {
        self.inner.doorbell.get()
    }
    pub(crate) fn note_run_inputs(&self, inputs: &[goat2_contracts::QueuedInput]) {
        self.inner.doorbell.get().inspect(|d| d.note_inputs(inputs));
    }

    pub fn doorbell_gate(&self) -> crate::push::doorbell::HostOutputGate {
        crate::push::doorbell::HostOutputGate(Arc::downgrade(&self.inner))
    }

    /// Settles a thread's notifications on every surface (N-2; goat2-host-ports `push::dismiss`).
    pub(crate) fn settle(&self, thread: &ThreadId, open_asks: u32, run: impl FnOnce(&Settle)) {
        let gate = self.doorbell_gate();
        let hub = self.inner.bot.presence().dismissals();
        let doorbell = self.inner.doorbell.get();
        run(&Settle {
            hub,
            doorbell,
            gate: &gate,
            thread,
            open_asks,
        });
    }

    pub fn append_replay(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.append_with(id, events, None, false)
    }

    /// Called under the approval registry's publication guard, before store and live delivery.
    pub fn redact_approval_events(&self, events: &mut [LogEvent]) {
        goat2_host_ports::core::redaction::redact_approval_events(
            self.inner.secrets.approval_values(),
            events,
        );
    }

    /// Seal tool outputs before taking `publish_order` / `approval_values` locks.
    pub fn seal_tool_outputs(&self, events: &mut [LogEvent]) -> SealedToolOutputs {
        let generation = self.inner.secrets.approval_values().generation();
        let mut originals = Vec::new();
        for (at, event) in events.iter_mut().enumerate() {
            if let LogEvent::ItemCompleted(done) = event {
                done.item.redact_screen_tool();
                if let Some(original) = self.seal_tool_output(&mut done.item.body) {
                    originals.push((at, original));
                }
            }
        }
        SealedToolOutputs {
            generation,
            originals,
        }
    }

    pub(super) fn seal_tool_output(
        &self,
        body: &mut goat2_contracts::TurnItemBody,
    ) -> Option<ToolOutput> {
        use goat2_host_ports::core::redaction::{SealedOriginal, seal_tool_output_with};
        seal_tool_output_with(
            self.inner.secrets.approval_values(),
            body,
            goat2_thread_store::seal_command_text,
            goat2_thread_store::seal_dynamic_copy,
            goat2_thread_store::seal_file_change_patch_text,
        )
        .map(|orig| match orig {
            SealedOriginal::Command(s) => ToolOutput::Command(s),
            SealedOriginal::Dynamic(v) => ToolOutput::Dynamic(v),
            SealedOriginal::FileChangePatch(s) => ToolOutput::FileChangePatch(s),
        })
    }

    /// Under the publication guard: reseal any changed outputs if a secret registered concurrently.
    pub fn reseal_tool_outputs(&self, events: &mut [LogEvent], sealed: SealedToolOutputs) {
        if self.inner.secrets.approval_values().generation() == sealed.generation {
            return;
        }
        for (at, original) in sealed.originals {
            if let Some(LogEvent::ItemCompleted(done)) = events.get_mut(at) {
                original.restore(&mut done.item.body);
                let _ = self.seal_tool_output(&mut done.item.body);
            }
        }
    }

    /// Append, flush to disk, then broadcast (the send boundary `run.started`).
    pub(crate) fn append_durable(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.append_with(id, events, None, true)
    }

    pub(crate) async fn append_durable_async(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.append_with_async(id, events, None, true).await
    }

    pub(super) async fn append_with_async(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
        pause_selection: Option<goat2_contracts::ModelSelection>,
        ring: bool,
    ) -> StoreResult<Appended> {
        let guard = self.async_publish_order(id).lock_owned().await;
        let (host, id) = (self.clone(), id.clone());
        run_blocking_with_deadline(guard, "append", move || {
            host.append_with_blocking(&id, events, pause_selection.as_ref(), ring)
        })
        .await
    }

    pub(super) fn append_with(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
        pause_selection: Option<&goat2_contracts::ModelSelection>,
        ring: bool,
    ) -> StoreResult<Appended> {
        goat2_thread_store::off_async_workers(|| {
            self.append_with_blocking(id, events, pause_selection, ring)
        })
    }

    pub(super) fn append_with_blocking(
        &self,
        id: &ThreadId,
        mut events: Vec<LogEvent>,
        pause_selection: Option<&goat2_contracts::ModelSelection>,
        ring: bool,
    ) -> StoreResult<Appended> {
        crate::secrets::redact_tool_outputs(&mut events);
        let sealed = self.seal_tool_outputs(&mut events);
        self.ordered_blocking(id, || {
            self.redact_for_store(&mut events, sealed);
            let touches_queue = events_touch_queue(&events);
            let appended = if let Some(expected) = pause_selection {
                self.inner
                    .store
                    .append_decided(id, &mut |card| {
                        if &card.engine.model_selection != expected {
                            for event in &mut events {
                                if let LogEvent::RunFinished(end) = event {
                                    end.stopped_by = None;
                                }
                            }
                        }
                        std::mem::take(&mut events)
                    })?
                    .ok_or_else(|| crate::store::StoreError::ThreadMissing(id.to_string()))?
            } else {
                self.inner.store.append(id, events)?
            };
            if touches_queue {
                self.bump_queue_revision_debounced(id, appended.card.applied_seq);
                self.refresh_overlay_card(id);
            }
            self.publish_inner(id, &appended, ring);
            Ok(appended)
        })
    }

    fn bump_queue_revision_debounced(&self, id: &ThreadId, applied_seq: u64) {
        use std::sync::atomic::Ordering;
        let has_rt = tokio::runtime::Handle::try_current().is_ok();
        {
            let Ok(mut qs) = self.inner.held_queues.lock() else {
                return;
            };
            if !has_rt
                || self
                    .inner
                    .engine_lifecycle
                    .shutting_down
                    .load(Ordering::SeqCst)
            {
                let _ = qs.bump_revision(&self.inner.opts.data_dir, id, applied_seq);
                return;
            }
            qs.bump_revision_in_memory(&self.inner.opts.data_dir, id);
        }
        self.inner.publish_order.queue_rev_notify.notify_one();
        self.ensure_queue_rev_worker();
    }

    fn ensure_queue_rev_worker(&self) {
        use std::sync::atomic::Ordering;
        if self
            .inner
            .engine_lifecycle
            .shutting_down
            .load(Ordering::SeqCst)
            || tokio::runtime::Handle::try_current().is_err()
            || self
                .inner
                .publish_order
                .queue_rev_worker_started
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        let handle = spawn_debounced_revision_worker(
            Arc::downgrade(&self.inner),
            Arc::clone(&self.inner.publish_order.queue_rev_notify),
            |inner| inner.engine_lifecycle.shutting_down.load(Ordering::SeqCst),
            |inner| &inner.held_queues,
        );
        self.track(&handle);
        if self
            .inner
            .engine_lifecycle
            .shutting_down
            .load(Ordering::SeqCst)
        {
            handle.abort();
        }
    }

    /// Runs `write` off the async workers under the thread's publish order (held across the sync
    /// and the publish: batches stay in order) and a ticket (`ApprovalValues::publishing`).
    pub(super) fn ordered<R>(&self, id: &ThreadId, write: impl FnOnce() -> R) -> R {
        goat2_thread_store::off_async_workers(|| self.ordered_blocking(id, write))
    }

    pub(super) fn ordered_blocking<R>(&self, id: &ThreadId, write: impl FnOnce() -> R) -> R {
        let order = self.publish_order(id);
        let _ordered = order.lock().expect("publish order");
        let _publishing = self.inner.secrets.approval_values().publishing();
        write()
    }

    /// Redaction under the approval values' publication guard, released before the store's
    /// durable write: a registration waits for a redaction, never for a disk sync.
    fn redact_for_store(&self, events: &mut [LogEvent], sealed: SealedToolOutputs) {
        let _publication = self.inner.secrets.approval_values().publication();
        self.reseal_tool_outputs(events, sealed);
        self.redact_approval_events(events);
    }

    /// Create a thread and broadcast its first line, under the same per-thread publish order as
    /// appends (a write that sees the new card cannot broadcast before `thread.created`).
    pub fn create(
        &self,
        id: &ThreadId,
        created: goat2_contracts::ThreadCreated,
    ) -> StoreResult<Appended> {
        let makers = super::session_fence::makers_of(
            created.parent.as_ref(),
            created.launched_by.as_ref(),
            created.side_chat_of.as_ref(),
        );
        let is_made_behind = self.is_one_behind_fence(&makers);
        let out: StoreResult<Appended> = self.ordered(id, || {
            let appended = self.inner.store.create(id, created)?;
            if is_made_behind {
                self.note_made_behind(id);
            }
            self.publish(id, &appended);
            Ok(appended)
        });
        let out = out?;
        self.ensure_queue_rev_worker();
        Ok(out)
    }

    pub(super) fn publish_order(&self, id: &ThreadId) -> Arc<Mutex<()>> {
        self.inner
            .publish_order
            .threads
            .lock()
            .expect("publish order")
            .entry(id.clone())
            .or_default()
            .clone()
    }

    pub(super) fn async_publish_order(&self, id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        self.inner.publish_order.async_threads.get(id)
    }

    /// Append and broadcast only if the thread is still at `expected` (the card a decision was
    /// made on, `crate::store::card_cursor`); `Ok(None)` when another write came first.
    pub fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        mut events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        goat2_thread_store::off_async_workers(|| {
            crate::secrets::redact_tool_outputs(&mut events);
            let sealed = self.seal_tool_outputs(&mut events);
            self.ordered_blocking(id, || {
                self.redact_for_store(&mut events, sealed);
                let appended = self.inner.store.append_if(id, expected, events)?;
                if let Some(appended) = &appended {
                    self.publish(id, appended);
                }
                Ok(appended)
            })
        })
    }

    /// Append and broadcast a snooze-timer wake conditionally on `expected`, recording the active
    /// timer wake in `attention` under the thread's publish lock before the store emits the card
    /// update so the very first broadcast card already carries `woke_at`.
    pub(crate) fn append_timer_wake(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        until: &str,
        event: LogEvent,
    ) -> StoreResult<Option<Appended>> {
        let (committed_wake, superseded_by_read, appended_out) =
            goat2_thread_store::off_async_workers(|| {
                let mut events = vec![event];
                crate::secrets::redact_tool_outputs(&mut events);
                let sealed = self.seal_tool_outputs(&mut events);
                self.ordered_blocking(id, || {
                    self.redact_for_store(&mut events, sealed);
                    let Some(current) = self.inner.store.card(id) else {
                        return (false, false, Ok(None));
                    };
                    if current.applied_seq != expected.seq
                        || current.epoch != expected.epoch
                        || current.snoozed_until.as_deref() != Some(until)
                    {
                        return (false, false, Ok(None));
                    }
                    let expected_seq = expected.seq.saturating_add(1);
                    let (record_wake, previous_wake) =
                        crate::bot::attention::begin_timer_wake(self, id, expected_seq, until);
                    match self.inner.store.append_if(id, expected, events) {
                        Ok(Some(appended)) => {
                            let mut committed = false;
                            let mut superseded = false;
                            if record_wake
                                && let Some(actual_seq) = appended.lines.last().map(|l| l.seq)
                            {
                                if crate::bot::attention::commit_timer_wake(
                                    self, id, actual_seq, until,
                                ) {
                                    committed = true;
                                } else {
                                    superseded = true;
                                }
                            } else {
                                crate::bot::attention::clear_acked_expired_snooze(self, id);
                            }
                            self.publish(id, &appended);
                            (committed, superseded, Ok(Some(appended)))
                        }
                        Ok(None) => {
                            if record_wake {
                                crate::bot::attention::rollback_timer_wake(self, id, previous_wake);
                            }
                            (false, false, Ok(None))
                        }
                        Err(err) => {
                            if record_wake {
                                crate::bot::attention::rollback_timer_wake(self, id, previous_wake);
                            }
                            (false, false, Err(err))
                        }
                    }
                })
            });
        if superseded_by_read {
            self.note_read_refreshed(std::slice::from_ref(id));
            self.publish_refreshed(id);
        } else if committed_wake && let Err(err) = crate::bot::attention::flush(self) {
            tracing::warn!(target: "goat2_host_core::core", thread = %id, %err, "ui-state.json not flushed after timer wake");
        }
        appended_out
    }

    /// Append events built from the thread's current card, as one step with the read (no other
    /// write lands between), then broadcast. `Ok(None)` when `build` returns nothing.
    pub fn append_decided(
        &self,
        id: &ThreadId,
        build: impl FnMut(&goat2_contracts::ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        goat2_thread_store::off_async_workers(|| self.append_decided_blocking(id, build))
    }

    /// Blocking core of [Self::append_decided] / [Self::append_decided_async]. Callers must
    /// already be off Tokio async workers.
    pub(super) fn append_decided_blocking(
        &self,
        id: &ThreadId,
        mut build: impl FnMut(&goat2_contracts::ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.ordered_blocking(id, || {
            // Taken before the store's locks, dropped once the batch is redacted, before its sync.
            let mut publication = Some(self.inner.secrets.approval_values().publication());
            let mut safe_build = |card: &goat2_contracts::ThreadCard| {
                let mut events = build(card);
                crate::secrets::redact_tool_outputs(&mut events);
                self.redact_approval_events(&mut events);
                drop(publication.take());
                events
            };
            let appended = self.inner.store.append_decided(id, &mut safe_build)?;
            if let Some(appended) = &appended {
                self.publish(id, appended);
            }
            Ok(appended)
        })
    }

    pub async fn append_decided_async<F>(
        &self,
        id: &ThreadId,
        build: F,
    ) -> StoreResult<Option<Appended>>
    where
        F: FnMut(&goat2_contracts::ThreadCard) -> Vec<LogEvent> + Send + 'static,
    {
        let guard = self.async_publish_order(id).lock_owned().await;
        let (host, id) = (self.clone(), id.clone());
        run_blocking_with_deadline(guard, "append_decided", move || {
            host.append_decided_blocking(&id, build)
        })
        .await
    }

    /// Atomically read all authoritative persisted PR links + active watches + the thread's
    /// current durable card, build events, and commit to the store before releasing locks.
    /// Lock order: `pr_watch_lock` -> `publish_order(id)` -> `approval_values` ->
    /// `forge.thread_prs_save_lock` -> `store` -> `runtime`/`pr_watch_cache` (strict DAG).
    pub(crate) async fn append_decided_with_pr_state(
        &self,
        id: &ThreadId,
        mut build: impl FnMut(
            &goat2_contracts::ThreadCard,
            &[goat2_contracts::ThreadCardPullRequest],
            bool,
        ) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        let _watch_guard = self.inner.forge.lock_pr_watch().await;
        self.ordered(id, || {
            // As in [Self::append_decided]: the guard covers the redaction, not the durable write.
            let mut publication = Some(self.inner.secrets.approval_values().publication());
            let appended = self
                .inner
                .forge
                .host()
                .with_linked_thread_prs(id, |linked| {
                    let watches = self
                        .inner
                        .forge
                        .lock_pr_watch_cache()
                        .expect("pr watch cache")
                        .get(id)
                        .cloned()
                        .unwrap_or_default();
                    let has_active_watch = !watches.is_empty();
                    let prs = project_card_pull_requests(linked, &watches, None);
                    let mut safe_build = |card: &goat2_contracts::ThreadCard| {
                        let mut events = build(card, &prs, has_active_watch);
                        crate::secrets::redact_tool_outputs(&mut events);
                        self.redact_approval_events(&mut events);
                        drop(publication.take());
                        events
                    };
                    self.inner.store.append_decided(id, &mut safe_build)
                })?;
            if let Some(appended) = &appended {
                self.publish(id, appended);
            }
            Ok(appended)
        })
    }

    pub(crate) fn publish(&self, id: &ThreadId, appended: &Appended) {
        self.publish_inner(id, appended, true);
    }

    pub(super) fn publish_inner(&self, id: &ThreadId, appended: &Appended, ring: bool) {
        if ring {
            self.settle(id, appended.card.open_asks, |s| s.resolved(&appended.lines));
        }
        if ring && let Some(doorbell) = self.inner.doorbell.get() {
            let card = &appended.card;
            let quiet = ring::is_quiet(card);
            ring::ring_for_lines(doorbell, id, card, &appended.lines, quiet, |request| {
                request.item_id.as_ref().is_some_and(|item| {
                    item.as_str()
                        .starts_with(actor::SESSION_REQUEST_ITEM_PREFIX)
                }) || crate::bot::decisions::human_required(&request.kind)
                    || request.kind == goat2_contracts::RequestKind::Resend
            });
        }
        if ring
            && appended.lines.iter().any(|line| match &line.event {
                LogEvent::RunFinished(_) => true,
                LogEvent::ThreadChanged(change) => {
                    change.archived_at.is_some() || change.runtime_mode.is_some()
                }
                _ => false,
            })
        {
            crate::bot::routing::parent_finished(self, id);
        }
        // A finished run's html.render pages can no longer be recovered by its rows (pool P3).
        for line in &appended.lines {
            if matches!(&line.event, LogEvent::ThreadChanged(c) if matches!(c.archived_at, Some(None)))
            {
                self.inner.files.archive_teardown().cancel(id.as_str());
            }
            // Its actor puts what already waits under the archive hold.
            if matches!(&line.event, LogEvent::ThreadChanged(c) if matches!(c.archived_at, Some(Some(_))))
                && (self.inner.store.fold(id)).is_some_and(|f| !f.queued_inputs.is_empty())
            {
                self.send(id, actor::Msg::Tick);
            }
            if let LogEvent::RunFinished(done) = &line.event {
                self.inner.files.html_renders().end_run(id, &done.run_id);
                self.inner.mcp.cell_recovery().end_run(id, &done.run_id);
                self.inner.mcp.end_turn_code_tasks(id);
                self.inner
                    .screen
                    .engine_router()
                    .run_finished_bg(id, done.run_id.as_str());
            }
            if let LogEvent::RequestResolved(resolved) = &line.event {
                self.inner
                    .screen
                    .ephemeral_scripts()
                    .purge_request(resolved.request_id.as_str());
                self.inner
                    .screen
                    .cell_journals()
                    .unpin_for_request(resolved.request_id.as_str());
            }
        }
        crate::bot::attention::noted(self, &appended.card, &appended.lines);
        crate::bot::alerts::noted(self, id, &appended.lines);
        crate::bot::guards::observed(self, id, &appended.lines);
        if ring {
            self.prompt_suggestions_observed(id, appended);
            self.outbound_webhooks()
                .noted(id, &appended.card, &appended.lines);
        }
        let watched = &self.inner.mesh.remote_dispatch().lines;
        watched.send(id, &appended.lines);
        // The card reaches `cards_tx` through the store's own card channel ([card_forward]), in
        // cardSeq order across threads; a send from here could overtake another thread's card.
        if let Some(live) = self.live_threads().get_mut(id) {
            for line in &appended.lines {
                match &line.event {
                    LogEvent::ItemCompleted(done) => {
                        live.running_items.remove(&done.item.id);
                    }
                    // Rows of an earlier run belong to native work that outlived it, and so do the
                    // subagents of this one that [Host::stream_end] left. Collected anew: a cleared
                    // table keeps its allocation while the entry idles.
                    LogEvent::RunFinished(done) => {
                        live.running_items = std::mem::take(&mut live.running_items)
                            .into_iter()
                            .filter(|(_, item)| {
                                matches!(item.body, goat2_contracts::TurnItemBody::Subagent { .. })
                                    || item.run_id.as_ref().is_some_and(|run| *run != done.run_id)
                            })
                            .collect();
                    }
                    _ => {}
                }
                let _ = live.tx.send(ThreadLive::Line(Arc::new(line.clone())));
            }
        }
        if appended
            .lines
            .iter()
            .any(|line| inbox_feed::touches_inbox(&line.event))
        {
            self.inner.bot.inbox_feed().poke();
        }
        // Wake waiting `handoff.create` and `grants::require_grant` callers on run end,
        // non-`Saved` request resolution, or mode/archive changes that affect preconditions.
        // (`Saved` notifies right after `SecretRequests::answer` confirms `unconfirmed = None`.)
        let wake_secret = appended.lines.iter().any(|line| match &line.event {
            LogEvent::RunFinished(_) => true,
            LogEvent::RequestResolved(r) => r.outcome != goat2_contracts::RequestOutcome::Saved,
            LogEvent::ThreadChanged(c) => {
                c.runtime_mode.is_some() || c.interaction_mode.is_some() || c.archived_at.is_some()
            }
            _ => false,
        });
        if wake_secret {
            self.notify_secret_request(id);
        }
        // Full access and the other modes differ in whether Google Workspace data is checked.
        if (appended.lines.iter()).any(
            |line| matches!(&line.event, LogEvent::ThreadChanged(c) if c.runtime_mode.is_some()),
        ) {
            self.workspace_transfer_setting_changed();
        }
    }

    /// Keep a bounded snapshot for late subscribers and broadcast without copying the item.
    pub(crate) fn item_started(&self, id: &ThreadId, mut item: Box<goat2_contracts::TurnItem>) {
        const MAX_RUNNING_ITEMS: usize = 4096;
        let _publication = self.inner.secrets.approval_values().publication();
        actor::redact_approval_item(self, &mut item);
        goat2_host_kit::genui_sanitize::sanitize_turn_item(&mut item);
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        if entry.running_items.len() >= MAX_RUNNING_ITEMS
            && !entry.running_items.contains_key(&item.id)
        {
            tracing::warn!(target: "goat2_host_core::core", thread = %id, "running item limit reached");
            return;
        }
        let item: Arc<goat2_contracts::TurnItem> = Arc::from(item);
        entry
            .running_items
            .insert(item.id.clone(), Arc::clone(&item));
        let _ = entry.tx.send(ThreadLive::ItemStarted(item));
    }

    /// Atomically update and rebroadcast the single best-matching currently running `goat_run` row
    /// for `(thread_id, run_id)` under the `live` lock so a completed or ended item can never be
    /// reinserted as running.
    pub fn rebroadcast_code_run_progress(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        snapshot: &crate::mcp::cell_recover::CodeRunSnapshot,
    ) {
        let _publication = self.inner.secrets.approval_values().publication();
        let mut live = self.live_threads();
        let Some(entry) = live.get_mut(thread_id) else {
            return;
        };
        let mut candidates: Vec<(&ItemId, &Arc<goat2_contracts::TurnItem>)> = entry
            .running_items
            .iter()
            .filter(|(_, item)| {
                item.run_id.as_ref() == Some(run_id)
                    && matches!(
                        &item.body,
                        goat2_contracts::TurnItemBody::DynamicTool {
                            tool_name,
                            input,
                            ..
                        } if goat2_contracts::is_code_run_tool_call(
                            tool_name.as_deref(),
                            input,
                        )
                    )
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        // Prefer an exact title match when multiple goat_run calls overlap; otherwise pick the
        // earliest started running item deterministically.
        candidates.sort_by(|(_, a), (_, b)| {
            let a_exact = snapshot.title.is_some() && a.title == snapshot.title;
            let b_exact = snapshot.title.is_some() && b.title == snapshot.title;
            b_exact
                .cmp(&a_exact)
                .then_with(|| a.ordinal.cmp(&b.ordinal))
                .then_with(|| a.started_at.cmp(&b.started_at))
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        let target_id = candidates[0].0.clone();
        let mut updated = (**candidates[0].1).clone();
        crate::mcp::cell_recover::apply_code_run_snapshot(&mut updated, snapshot, true);
        actor::redact_approval_item(self, &mut updated);
        goat2_host_kit::genui_sanitize::sanitize_turn_item(&mut updated);
        let updated: Arc<goat2_contracts::TurnItem> = Arc::from(Box::new(updated));
        entry.running_items.insert(target_id, Arc::clone(&updated));
        let _ = entry.tx.send(ThreadLive::ItemStarted(updated));
    }

    /// Streaming text for an unfinished item (never stored).
    pub fn stream_text(
        &self,
        id: &ThreadId,
        item_id: &ItemId,
        kind: ContentStreamKind,
        text: &str,
    ) {
        let started = {
            let live = self.live_threads();
            live.get(id)
                .is_some_and(|entry| entry.streaming.iter().any(|s| &s.item_id == item_id))
        };
        // Only this thread's actor streams its items, so the item is still new below. Read before
        // the live lock: the card takes the store's lock.
        let start = (!started).then(|| {
            let after_seq = self.inner.store.card(id).map_or(0, |card| card.applied_seq);
            let hidden = kind == ContentStreamKind::AssistantText
                && self.runtime_of(id).is_some_and(|rt| {
                    rt.kind == Some(ThreadKind::Bot)
                        && rt.active_run.is_some()
                        && !rt.run_has_person
                });
            (after_seq, crate::util::now_rfc3339(), hidden)
        });
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        if entry.ended.contains(item_id) {
            tracing::debug!(target: "goat2_host_core::core", thread = %id, item = %item_id, "delta after the item's stream ended: dropped");
            return;
        }
        let (stream_id, emitted, stream_kind, new_tail, hidden) =
            match entry.streaming.iter_mut().find(|s| &s.item_id == item_id) {
                Some(stream) => {
                    if stream.kind != kind {
                        tracing::debug!(
                            target: "goat2_host_core::core",
                            ?item_id,
                            first_kind = ?stream.kind,
                            ?kind,
                            "stream kind changed; retaining first kind"
                        );
                    }
                    let had_tail = stream.holds_command_tail();
                    let emitted = stream.gate_emit(Some(text));
                    (
                        stream.stream,
                        emitted,
                        stream.kind,
                        !had_tail && stream.holds_command_tail(),
                        stream.hidden,
                    )
                }
                None => {
                    let (after_seq, at, hidden) = start.unwrap_or_default();
                    let stream_id = STREAM_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let mut stream = StreamingText {
                        item_id: item_id.clone(),
                        stream: stream_id,
                        kind,
                        text: String::new(),
                        units: 0,
                        base: 0,
                        written: 0,
                        after_seq,
                        at,
                        genui_gate: goat2_host_kit::genui_sanitize::GenUiStreamGate::for_kind(kind),
                        hidden,
                    };
                    let emitted = stream.gate_emit(Some(text));
                    let new_tail = stream.holds_command_tail();
                    entry.streaming.push(stream);
                    (stream_id, emitted, kind, new_tail, hidden)
                }
            };
        if new_tail {
            bound_command_tails(&mut live);
        }
        if hidden {
            return;
        }
        let entry = live.get_mut(id).expect("inserted above");
        send_live_text(&entry.tx, item_id.clone(), stream_id, stream_kind, emitted);
    }

    /// The engine said this message is a working note. In a bot chat none of its live text is sent
    /// (true); other threads show it.
    pub(crate) fn mute_working_note(&self, id: &ThreadId, item_id: &ItemId) -> bool {
        let muted = self.is_bot_conversation(id);
        if muted {
            let mut live = self.inner.live.lock().expect("live");
            let entry = live.entry(id.clone()).or_insert_with(new_live);
            entry.ended.insert(item_id.clone());
        }
        muted
    }

    pub(crate) fn usage_update(
        &self,
        id: &ThreadId,
        usage: goat2_contracts::ThreadTokenUsageSnapshot,
    ) {
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        let _ = entry.tx.send(ThreadLive::Usage {
            usage: Box::new(usage),
            updated_at: crate::util::now_rfc3339(),
        });
    }

    /// Tells the thread's live subscribers its next-prompt suggestion changed (None clears it).
    /// A subscriber that joins later reads the current one.
    pub(crate) fn prompt_suggestion_update(&self, id: &ThreadId, s: Option<PromptSuggestion>) {
        if let Some(entry) = self.live_threads().get_mut(id) {
            let _ = entry.tx.send(ThreadLive::PromptSuggestion(s.map(Box::new)));
        }
    }

    #[track_caller]
    fn live_threads(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, LiveThread>> {
        self.inner.live.lock().expect("live")
    }

    /// An item of the thread is streaming text now.
    pub fn is_streaming(&self, id: &ThreadId) -> bool {
        self.live_threads()
            .get(id)
            .is_some_and(|l| !l.streaming.is_empty())
    }

    /// The item's stream ended: it leaves the live set (call it BEFORE appending the item's
    /// item.completed, see [StreamingText]) and later deltas of the item in this run are dropped.
    pub fn stream_done(&self, id: &ThreadId, item_id: &ItemId) {
        let mut live = self.live_threads();
        // Recorded even when the thread has no live entry yet (no subscriber, no delta so far):
        // a trailing delta must not start the item's stream after its item.completed.
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        if let Some(pos) = entry.streaming.iter().position(|s| &s.item_id == item_id) {
            let mut s = entry.streaming.remove(pos);
            let tail = s.gate_emit(None).filter(|_| !s.hidden);
            send_live_text(&entry.tx, s.item_id, s.stream, s.kind, tail);
        }
        entry.ended.insert(item_id.clone());
        let _ = entry.tx.send(ThreadLive::TextDone {
            item_id: item_id.clone(),
        });
    }

    /// One running item of the thread (live, [Self::item_started]), e.g. the question a request
    /// inside a run refers to.
    pub fn running_item(
        &self,
        id: &ThreadId,
        item_id: &ItemId,
    ) -> Option<Arc<goat2_contracts::TurnItem>> {
        self.live_threads()
            .get(id)
            .and_then(|entry| entry.running_items.get(item_id).cloned())
    }

    /// Whether a tool or other item of the thread is running (live, [Self::item_started]).
    pub(crate) fn is_item_running(&self, id: &ThreadId, item: &goat2_contracts::ItemId) -> bool {
        self.live_threads()
            .get(id)
            .is_some_and(|entry| entry.running_items.contains_key(item))
    }

    pub(crate) fn has_running_items(&self, id: &ThreadId) -> bool {
        self.live_threads().get(id).is_some_and(|entry| {
            entry
                .running_items
                .values()
                .any(|item| !matches!(item.body, goat2_contracts::TurnItemBody::Error { .. }))
        })
    }

    pub(crate) fn running_items_clear(&self, id: &ThreadId) {
        self.running_items_end(id, &[]);
    }

    /// The running items of the thread ended, except `keep`: rows of native work that outlived its
    /// turn, which no later run's end concerns.
    pub(crate) fn running_items_end(&self, id: &ThreadId, keep: &[ItemId]) {
        if let Some(entry) = self.live_threads().get_mut(id) {
            entry.keep_running_items(keep);
        }
    }

    /// Every stream of the thread ended and nothing of it runs any more.
    pub(crate) fn stream_clear(&self, id: &ThreadId) {
        self.stream_end(id, &[]);
    }

    /// [Self::stream_clear] that leaves the rows of `keep` running ([Self::running_items_end]).
    pub(crate) fn stream_end(&self, id: &ThreadId, keep: &[ItemId]) {
        let mut live = self.live_threads();
        if let Some(entry) = live.get_mut(id) {
            // Fresh tables: cleared ones keep their allocation while the entry idles.
            entry.keep_running_items(keep);
            entry.ended = std::collections::HashSet::new();
            for mut s in std::mem::take(&mut entry.streaming) {
                let tail = s.gate_emit(None).filter(|_| !s.hidden);
                send_live_text(&entry.tx, s.item_id.clone(), s.stream, s.kind, tail);
                let _ = entry.tx.send(ThreadLive::TextDone { item_id: s.item_id });
            }
        }
        // The run's end is when an unwatched thread's entry turns idle.
        live_residency::enforce(&mut live, self.inner.opts.live_idle_budget_bytes);
    }

    /// [crate::api::WsHost::live_streams]: a lookup under the live lock, nothing cloned.
    pub fn live_streams(&self, id: &ThreadId, streams: &[u64]) -> HashSet<u64> {
        let live = self.live_threads();
        let Some(entry) = live.get(id) else {
            return HashSet::new();
        };
        streams
            .iter()
            .copied()
            .filter(|wanted| entry.streaming.iter().any(|s| s.stream == *wanted))
            .collect()
    }

    /// The items still streaming, with their text so far: what a run that ends now cut off
    /// (actor.rs `finish_run` stores them as interrupted items).
    pub(super) fn unfinished_streams(&self, id: &ThreadId) -> Vec<StreamingText> {
        let live = self.live_threads();
        live.get(id)
            .map(|entry| entry.streaming.clone())
            .unwrap_or_default()
    }

    pub fn watch(&self, id: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        entry.last_use = live_residency::next_use();
        let snapshot = entry
            .streaming
            .iter()
            .filter(|s| !s.hidden)
            .map(|s| {
                let (base, text) = s.sendable();
                StreamingItem {
                    stream_kind: s.kind,
                    item_id: s.item_id.clone(),
                    stream: s.stream,
                    base,
                    text: text.to_owned(),
                }
            })
            .collect();
        let rx = entry.tx.subscribe();
        // A watch is when another thread's entry is most often found idle (its viewer moved on);
        // this one is hot now (it has a receiver).
        live_residency::enforce(&mut live, self.inner.opts.live_idle_budget_bytes);
        self.inner.pressure.live_sweep.wake(); // it may leave with no hook: the sweep has work now
        (rx, snapshot)
    }
}
