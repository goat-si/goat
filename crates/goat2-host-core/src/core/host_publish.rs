//! The write path: append, tool-output sealing, publish and live streams: [Host] methods moved out of `core/mod.rs` unchanged (PART_HOT W3 slice 8).

use super::*;
use goat2_contracts::PromptSuggestion;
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

struct AsyncPublishOrders {
    threads: HashMap<ThreadId, std::sync::Weak<tokio::sync::Mutex<()>>>,
    prune_at: usize,
}

impl Default for AsyncPublishOrders {
    fn default() -> Self {
        Self {
            threads: HashMap::new(),
            prune_at: 256,
        }
    }
}

#[derive(Default)]
pub(super) struct PublicationOrder {
    pub(super) threads: Mutex<HashMap<ThreadId, Arc<Mutex<()>>>>,
    /// Per-thread async FIFO queue gate acquired before entering `spawn_blocking` and moved into
    /// the blocking task (`OwnedMutexGuard`). Weak entries prevent unbounded growth on delete.
    async_threads: Mutex<AsyncPublishOrders>,
    display_moves: Mutex<()>,
    /// Wake signal for the single persistent debounced `held_queues` revision flusher.
    queue_rev_notify: Arc<tokio::sync::Notify>,
    /// Whether the single persistent debounced `held_queues` revision flusher has been started.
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
        let values = self.inner.secrets.approval_values();
        for event in &mut *events {
            match event {
                LogEvent::RequestOpened(opened)
                    if opened.kind == goat2_contracts::RequestKind::Approval =>
                {
                    opened.summary = values.redact(&opened.summary);
                    if let Some(context) = &mut opened.context {
                        *context = values.redact(context);
                    }
                    if let Some(item) = &mut opened.item {
                        actor::redact_approval_item(self, item);
                    }
                    if let Some(options) = &mut opened.options {
                        for option in options {
                            option.label = values.redact(&option.label);
                            option.consequence = values.redact(&option.consequence);
                        }
                    }
                }
                LogEvent::ItemCompleted(done)
                    if matches!(
                        done.item.body,
                        goat2_contracts::TurnItemBody::ApprovalRequest { .. }
                    ) =>
                {
                    actor::redact_approval_item(self, &mut done.item);
                }
                // Tool output is kept in a blob: live MCP secret values never reach it. The
                // output was sealed before the lock ([Self::seal_tool_outputs]), so this reads at
                // most the kept size.
                LogEvent::ItemCompleted(done) => {
                    actor::redact_approval_item(self, &mut done.item);
                    actor::redact_tool_output_values(self, &mut done.item.body);
                }
                _ => {}
            }
        }
        goat2_host_kit::genui_sanitize::sanitize_log_events(events);
    }

    /// Tool output, before any lock: live MCP secret values removed from the whole output, then
    /// sealed as the store keeps it (the shared ruleset, the 256 KiB cap), so the work under the
    /// thread's publish order and the approval values' publication guard (which another thread's
    /// append also takes) stays bounded by the kept size. The originals of outputs the seal
    /// changed are kept for [Self::reseal_tool_outputs] ([Self::seal_tool_output]).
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

    /// Seal one tool item's output in place. The output is moved out of the item, never cloned;
    /// live MCP secret values are removed into a copy only when one occurs in it; the store's rules
    /// then seal from that text, borrowed. Returns the original whenever the kept output differs
    /// from it (cut, or anything redacted): a value registered before the publication guard can
    /// then have lost a piece to the cut, or been split by an earlier value or a ruleset token
    /// redacted inside it, and the guarded exact-match pass cannot see a split value; only a reseal
    /// from the original removes it (review r1 P1). An output the seal left unchanged still holds
    /// such a value whole for the guarded pass, so its original is dropped here: the common path
    /// keeps no original and never clones it (the store's redaction still writes the kept text
    /// anew, and a live value that occurs adds one redacted copy).
    pub(super) fn seal_tool_output(
        &self,
        body: &mut goat2_contracts::TurnItemBody,
    ) -> Option<ToolOutput> {
        use goat2_contracts::TurnItemBody;
        let values = self.inner.secrets.approval_values();
        match body {
            TurnItemBody::CommandExecution {
                output,
                output_omitted,
                ..
            } if output.as_ref().is_some_and(|o| !o.is_empty()) => {
                let original = output.take().expect("checked above");
                let redacted = values
                    .occurs_in(&original)
                    .then(|| values.redact(&original));
                match goat2_thread_store::seal_command_text(
                    redacted.as_deref().unwrap_or(&original),
                ) {
                    Some((kept, cut)) => {
                        let changed = cut || kept != original;
                        *output = Some(kept);
                        changed.then_some(ToolOutput::Command(original))
                    }
                    None => {
                        *output_omitted = Some(true);
                        None
                    }
                }
            }
            TurnItemBody::DynamicTool {
                output,
                output_omitted,
                ..
            } if output.as_ref().is_some_and(|o| !o.is_null()) => {
                let original = output.take().expect("checked above");
                let redacted = actor::json_values_occur(values, &original)
                    .then(|| actor::json_values_redacted(values, &original));
                match goat2_thread_store::seal_dynamic_copy(redacted.as_ref().unwrap_or(&original))
                {
                    Some((kept, cut)) => {
                        let changed = cut || kept != original;
                        *output = Some(kept);
                        changed.then_some(ToolOutput::Dynamic(original))
                    }
                    None => {
                        *output_omitted = Some(true);
                        None
                    }
                }
            }
            TurnItemBody::FileChange {
                patch,
                patch_omitted,
                ..
            } if patch.as_ref().is_some_and(|p| !p.is_empty()) => {
                let original = patch.take().expect("checked above");
                let redacted = (!values.is_empty()).then(|| {
                    goat2_thread_store::scrub_unified_patch_with(&original, |text| {
                        values.redact(text)
                    })
                });
                match goat2_thread_store::seal_file_change_patch_text(
                    redacted.as_deref().unwrap_or(&original),
                ) {
                    Some((kept, ruleset_changed)) => {
                        let changed = ruleset_changed || kept != original;
                        *patch = Some(kept);
                        changed.then_some(ToolOutput::FileChangePatch(original))
                    }
                    None => {
                        *patch_omitted = Some(true);
                        None
                    }
                }
            }
            _ => None,
        }
    }

    /// Under the publication guard: when a value became live after [Self::seal_tool_outputs]
    /// read the registrations, an output the seal changed may keep a piece of that value (at the
    /// cut, or around an earlier redaction that split it), which the guarded exact-match pass
    /// cannot see (review P0, r1 P1). Then those outputs are redacted and sealed again from their
    /// originals, here, under the guard: a full pass over each changed output of the batch (up to
    /// `TOOL_OUTPUT_READ_MAX_BYTES`, 64 MiB, about 0.3 s in release, each) while other threads'
    /// appends wait, only when a registration races this append.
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

    /// Async counterpart to [Self::append_durable] offloaded onto `tokio::task::spawn_blocking`.
    pub(crate) async fn append_durable_async(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.append_with_async(id, events, None, true).await
    }

    /// Async counterpart to [Self::append_with] offloaded onto `tokio::task::spawn_blocking`.
    ///
    /// Acquires the thread's async FIFO gate (`async_publish_order`) before spawning and moves
    /// the `OwnedMutexGuard` into the blocking task so:
    /// 1. Concurrent async appends for the same thread wait asynchronously (zero blocking-pool
    ///    threads parked behind a per-thread burst).
    /// 2. Dropping a caller future mid-flight still holds the async gate until the in-flight
    ///    blocking commit and publication complete, so a subsequent append cannot overtake it.
    pub(super) async fn append_with_async(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
        pause_selection: Option<goat2_contracts::ModelSelection>,
        ring: bool,
    ) -> StoreResult<Appended> {
        let async_order = self.async_publish_order(id);
        let async_guard = async_order.lock_owned().await;
        let host = self.clone();
        let id = id.clone();
        tokio::task::spawn_blocking(move || {
            let _async_guard = async_guard;
            host.append_with_blocking(&id, events, pause_selection.as_ref(), ring)
        })
        .await
        .map_err(|err| {
            crate::store::StoreError::Io(std::io::Error::other(format!(
                "append blocking task failed: {err}"
            )))
        })?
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

    /// Blocking core of [Self::append_with] / [Self::append_with_async]. Callers must already be
    /// off Tokio async worker threads (inside `spawn_blocking` or `off_async_workers`).
    pub(super) fn append_with_blocking(
        &self,
        id: &ThreadId,
        mut events: Vec<LogEvent>,
        pause_selection: Option<&goat2_contracts::ModelSelection>,
        ring: bool,
    ) -> StoreResult<Appended> {
        // Lane A syncs send-boundary batches (run.started) before append returns.
        // Redact and seal before taking `publish_order(id)` and `approval_values().publishing()`,
        // while already off the Tokio async workers so large outputs never stall workers or other
        // threads' approval registrations.
        crate::secrets::redact_tool_outputs(&mut events);
        let sealed = self.seal_tool_outputs(&mut events);
        self.ordered_blocking(id, || {
            self.redact_for_store(&mut events, sealed);
            let touches_queue = events.iter().any(|e| {
                matches!(
                    e,
                    LogEvent::InputAccepted(_)
                        | LogEvent::InputChanged(_)
                        | LogEvent::InputDelivered(_)
                        | LogEvent::InputSteering(_)
                        | LogEvent::RunFinished(_)
                ) || matches!(e, LogEvent::RunStarted(s) if !s.input_ids.is_empty())
                    || matches!(
                        e,
                        LogEvent::RequestResolved(r)
                            if r.outcome == goat2_contracts::RequestOutcome::Resend
                    )
            });
            let appended = if let Some(expected) = pause_selection {
                // A model change can race the engine's interruption. Decide the marker on the same
                // locked card that receives the finish, retaining all normal publication effects.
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

    /// Increment `held_queues` revision in memory immediately (so CAS/snapshots never see stale
    /// revisions) and wake the single persistent 50 ms debounced `spawn_blocking` flusher.
    /// Falls back to immediate synchronous persistence during host shutdown or outside a Tokio
    /// runtime.
    fn bump_queue_revision_debounced(&self, id: &ThreadId, applied_seq: u64) {
        use std::sync::atomic::Ordering;

        let has_runtime = tokio::runtime::Handle::try_current().is_ok();
        {
            let Ok(mut qs) = self.inner.held_queues.lock() else {
                return;
            };
            if self
                .inner
                .engine_lifecycle
                .shutting_down
                .load(Ordering::SeqCst)
                || !has_runtime
            {
                let _ = qs.bump_revision(&self.inner.opts.data_dir, id, applied_seq);
                return;
            }
            qs.bump_revision_in_memory(&self.inner.opts.data_dir, id);
        }
        // Store the permit before starting the worker (if not started yet) so the worker's first
        // `notified().await` wakes immediately with zero lost-wakeup window.
        self.inner.publish_order.queue_rev_notify.notify_one();
        self.ensure_queue_rev_worker();
    }

    /// Lazily spawn at most one persistent debounced `queue-revisions.json` flush task for the
    /// lifetime of this host (tracked in `self.inner.tasks` so `Host::shutdown` aborts and reaps
    /// it cleanly, while holding `Weak<Inner>` so it never delays drop).
    fn ensure_queue_rev_worker(&self) {
        use std::sync::atomic::Ordering;
        const DEBOUNCE: Duration = Duration::from_millis(50);

        if self
            .inner
            .engine_lifecycle
            .shutting_down
            .load(Ordering::SeqCst)
            || tokio::runtime::Handle::try_current().is_err()
        {
            return;
        }
        if self
            .inner
            .publish_order
            .queue_rev_worker_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let notify = Arc::clone(&self.inner.publish_order.queue_rev_notify);
        let handle = tokio::spawn(async move {
            loop {
                notify.notified().await;
                tokio::time::sleep(DEBOUNCE).await;
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                if inner.engine_lifecycle.shutting_down.load(Ordering::SeqCst) {
                    return;
                }
                let _ = tokio::task::spawn_blocking(move || {
                    loop {
                        let snapshot = {
                            let Ok(qs) = inner.held_queues.lock() else {
                                return;
                            };
                            match qs.snapshot_dirty_revisions() {
                                Some(snap) => snap,
                                None => return,
                            }
                        };
                        let (snap_gen, dir, revisions) = snapshot;
                        let (tmp, target) =
                            match goat2_host_ports::core::queue_revision::write_revisions_temp_file(
                                &dir, &revisions,
                            ) {
                                Ok(paths) => paths,
                                Err(err) => {
                                    tracing::warn!(
                                        target: "goat2_host_core::core",
                                        %err,
                                        "could not write queue-revisions temp file"
                                    );
                                    return;
                                }
                            };
                        let commit = {
                            let Ok(mut qs) = inner.held_queues.lock() else {
                                let _ = std::fs::remove_file(&tmp);
                                return;
                            };
                            qs.commit_revisions_temp(snap_gen, &tmp, &target)
                        };
                        if let Err(err) = commit {
                            tracing::warn!(
                                target: "goat2_host_core::core",
                                %err,
                                "could not commit queue-revisions.json"
                            );
                            return;
                        }
                    }
                })
                .await;
            }
        });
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

    /// Core of [Self::ordered] when the caller is already running off Tokio async workers.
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

    /// Per-thread async FIFO mutex acquired before entering `spawn_blocking`.
    /// Lock DAG: `fence_lock(id)` -> `pr_watch_lock` -> `async_publish_order(id)` ->
    /// `{title_running, google_purges.starts}` -> `publish_order(id)` -> `approval_values` ->
    /// `store` -> `held_queues` -> `{live, runtime, tasks}`.
    pub(super) fn async_publish_order(&self, id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        let mut state = self
            .inner
            .publish_order
            .async_threads
            .lock()
            .expect("async publish order");
        if let Some(existing) = state.threads.get(id).and_then(std::sync::Weak::upgrade) {
            return existing;
        }
        if state.threads.len() >= state.prune_at {
            state.threads.retain(|_, v| v.strong_count() > 0);
            state.prune_at = (state.threads.len() * 2).max(256);
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        state.threads.insert(id.clone(), Arc::downgrade(&lock));
        lock
    }

    /// Append and broadcast only if the thread is still at `expected` (the card a decision was
    /// made on, `crate::store::card_cursor`); `Ok(None)` when another write came first.
    pub(crate) fn append_if(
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

    /// Async counterpart to [Self::append_decided] offloaded onto `tokio::task::spawn_blocking`
    /// under the thread's async FIFO gate, propagating any active `CALL_BRAIN_DEADLINE`.
    pub async fn append_decided_async<F>(
        &self,
        id: &ThreadId,
        build: F,
    ) -> StoreResult<Option<Appended>>
    where
        F: FnMut(&goat2_contracts::ThreadCard) -> Vec<LogEvent> + Send + 'static,
    {
        let async_order = self.async_publish_order(id);
        let async_guard = async_order.lock_owned().await;
        let host = self.clone();
        let id = id.clone();
        let deadline = goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
            .try_with(|d| *d)
            .ok();
        tokio::task::spawn_blocking(move || {
            let _async_guard = async_guard;
            let run = move || host.append_decided_blocking(&id, build);
            match deadline {
                Some(d) => goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE.sync_scope(d, run),
                None => run(),
            }
        })
        .await
        .map_err(|err| {
            crate::store::StoreError::Io(std::io::Error::other(format!(
                "append_decided blocking task failed: {err}"
            )))
        })?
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
        crate::bot::attention::noted(self, id, &appended.lines);
        crate::bot::alerts::noted(self, id, &appended.lines);
        crate::bot::guards::observed(self, id, &appended.lines);
        if ring {
            self.prompt_suggestions_observed(id, appended);
            self.outbound_webhooks()
                .noted(id, &appended.card, &appended.lines);
        }
        // The card reaches `cards_tx` through the store's own card channel ([card_forward]), in
        // cardSeq order across threads; a send from here could overtake another thread's card.
        if let Some(live) = self.live_threads().get_mut(id) {
            for line in &appended.lines {
                match &line.event {
                    LogEvent::ItemCompleted(done) => {
                        live.running_items.remove(&done.item.id);
                    }
                    // A fresh table: a cleared one keeps its allocation while the entry idles.
                    LogEvent::RunFinished(_) => live.running_items = HashMap::new(),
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
    pub(crate) fn has_running_items(&self, id: &ThreadId) -> bool {
        self.live_threads().get(id).is_some_and(|entry| {
            entry
                .running_items
                .values()
                .any(|item| !matches!(item.body, goat2_contracts::TurnItemBody::Error { .. }))
        })
    }

    pub(crate) fn running_items_clear(&self, id: &ThreadId) {
        if let Some(entry) = self.live_threads().get_mut(id) {
            entry.running_items = HashMap::new();
        }
    }

    /// Every stream of the thread ended (the run's end: call it BEFORE appending the cut items
    /// and run.finished, see [StreamingText]).
    pub(crate) fn stream_clear(&self, id: &ThreadId) {
        let mut live = self.live_threads();
        if let Some(entry) = live.get_mut(id) {
            // Fresh tables: cleared ones keep their allocation while the entry idles.
            entry.running_items = HashMap::new();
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
