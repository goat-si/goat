//! Per-thread plumbing on [Host]: fences, interrupts, tracked tasks, actors, PR sync, published
//! deletes, held queues and provider readiness; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

impl Host {
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_lock_bots(
        &self,
    ) -> std::sync::LockResult<std::sync::MutexGuard<'_, Vec<goat2_contracts::BotProfile>>> {
        self.inner.bot.lock_bots()
    }

    pub fn fence_lock(&self, id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        let mut fences = self.inner.fences.lock().expect("fences");
        if let Some(fence) = fences.get(id) {
            return fence.clone();
        }
        // A new entry: once the map has doubled since its last sweep, drop the fences nobody
        // holds or waits for (handles are only made under this lock, so a count of 1 cannot
        // grow meanwhile). Amortized O(1); a deleted thread's fence goes in [Host::forget_thread].
        if fences.len() >= FENCE_SWEEP_MIN && fences.len().is_power_of_two() {
            fences.retain(|_, fence| Arc::strong_count(fence) > 1);
        }
        fences.entry(id.clone()).or_default().clone()
    }

    /// Threads with a fence entry now (tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn fence_entries(&self) -> usize {
        self.inner
            .fences
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Ask an existing thread actor to stop its warm idle engine session before restoring or
    /// rebinding its worktree. Returns `Err(())` if the actor is busy.
    pub async fn stop_idle_session_for_workspace(&self, id: &ThreadId) -> Result<(), ()> {
        self.stop_idle_session_for_workspace_generation(id, None)
            .await
    }

    pub async fn stop_idle_session_for_workspace_generation(
        &self,
        id: &ThreadId,
        generation: Option<u64>,
    ) -> Result<(), ()> {
        let tx = self.inner.actors.lock().expect("actors").get(id).cloned();
        let Some(tx) = tx else {
            return Ok(());
        };
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        // Inside an MCP call of the Pool's main bot (GOAT2_POOL=1) the stop carries the call's
        // brain deadline: the actor drops it if it takes it later, and checks it before it acts.
        let msg = actor::Msg::StopIdleForWorkspace(generation, reply_tx);
        let msg = match goat2_host_ports::brain_deadline::call_brain_deadline() {
            Some(deadline) => actor::Msg::Fenced(deadline, Box::new(msg)),
            None => msg,
        };
        if tx.send(msg).is_err() {
            return Ok(());
        }
        match reply_rx.await {
            Ok(Ok(())) => Ok(()),
            _ => Err(()),
        }
    }

    /// Interrupt one run of a thread (stop_agents; P5-M's v1 `thread.interrupt`), fenced in the
    /// thread's actor: with `args.run_id` only that run (another active run, or none, answers
    /// already_finished and does nothing), else the active run (or nothing_to_interrupt). It
    /// never stops the run's wait-mode children: their waits end with the run, they keep
    /// running. `hold_queue` holds the queue as the Stop button does (released by
    /// resume_queue or a send that releases a Stop hold); false leaves it, so the next queued
    /// input starts. The caller authorizes (a parent's child, the person's own thread).
    pub async fn interrupt_thread(
        &self,
        args: crate::api::InterruptArgs,
        hold_queue: bool,
    ) -> Result<crate::api::InterruptOutcome, actor::Refusal> {
        if args.stop_cascade {
            return Err(actor::Refusal::new(
                crate::api::Reason::NotAvailable,
                "stopCascade is not available for an interrupt",
            ));
        }
        let crate::api::InterruptArgs {
            thread_id,
            run_id,
            reason,
            stopped_by,
            ..
        } = args;
        commands::ask(self, &thread_id, |reply| actor::Msg::Interrupt {
            run_id,
            hold: hold_queue,
            reason,
            stopped_by,
            cascade: false,
            reply,
        })
        .await
    }

    /// Fenced cascading interrupt for `stop_agents` on a child thread: atomically checks `run_id`
    /// inside the target actor before holding its queue (`hold_queue`) and stopping wait-mode
    /// children with `hold_queue`. Keeps [`Self::interrupt_thread`] non-cascading.
    pub(crate) async fn interrupt_thread_cascading(
        &self,
        args: crate::api::InterruptArgs,
        hold_queue: bool,
    ) -> Result<crate::api::InterruptOutcome, actor::Refusal> {
        let crate::api::InterruptArgs {
            thread_id,
            run_id,
            reason,
            stopped_by,
            ..
        } = args;
        commands::ask(self, &thread_id, |reply| actor::Msg::Interrupt {
            run_id,
            hold: hold_queue,
            reason,
            stopped_by,
            cascade: true,
            reply,
        })
        .await
    }

    /// Like [`Self::interrupt_thread`], enforcing `ceiling` inside the target thread actor before
    /// interrupting.
    pub async fn interrupt_thread_with_ceiling(
        &self,
        args: crate::api::InterruptArgs,
        hold_queue: bool,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> Result<crate::api::InterruptOutcome, actor::Refusal> {
        if args.stop_cascade {
            return Err(actor::Refusal::new(
                crate::api::Reason::NotAvailable,
                "stopCascade is not available for an interrupt",
            ));
        }
        let crate::api::InterruptArgs {
            thread_id,
            run_id,
            reason,
            stopped_by,
            ..
        } = args;
        commands::ask(self, &thread_id, |reply| actor::Msg::InterruptWithCeiling {
            run_id,
            hold: hold_queue,
            reason,
            stopped_by,
            ceiling,
            reply,
        })
        .await
    }

    /// Like [`Self::organize`], enforcing `ceiling` atomically against the target card's live
    /// `runtime_mode` under the card write lock.
    pub async fn organize_with_ceiling(
        &self,
        id: &ThreadId,
        op: crate::thread_actions::OrganizeOp,
        ceiling: goat2_contracts::RuntimeMode,
    ) -> Result<goat2_contracts::ThreadCard, actor::Refusal> {
        commands::ask(self, id, |tx| {
            actor::Msg::OrganizeWithCeiling(op, ceiling, tx)
        })
        .await
    }

    pub fn track(&self, task: &tokio::task::JoinHandle<()>) {
        self.inner
            .tasks
            .lock()
            .expect("tasks")
            .push(task.abort_handle());
    }

    /// How many tasks were tracked so far (tests: mark before a step that spawns some).
    #[cfg(any(test, feature = "test-support"))]
    pub fn tracked_tasks(&self) -> usize {
        self.inner.tasks.lock().expect("tasks").tracked()
    }

    /// Handles of tracked tasks the host still keeps (finished ones are dropped as it goes).
    #[cfg(any(test, feature = "test-support"))]
    pub fn kept_task_handles(&self) -> usize {
        self.inner
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .kept()
    }

    /// Aborts every task tracked after the first `from` (tests: a task stopped before it ran).
    #[cfg(all(any(test, feature = "test-support"), unix))]
    pub fn abort_tracked_since(&self, from: usize) {
        for task in self
            .inner
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .since(from)
        {
            task.abort();
        }
    }

    /// Whether every task tracked after the first `from` has finished.
    #[cfg(test)]
    pub(crate) fn tracked_finished_since(&self, from: usize) -> bool {
        self.inner
            .tasks
            .lock()
            .expect("tasks")
            .since(from)
            .all(|task| task.is_finished())
    }

    /// The actor mailbox for a thread, spawning the actor if needed. `None` if the thread is
    /// not in the store.
    pub fn actor(&self, id: &ThreadId) -> Option<mpsc::UnboundedSender<Msg>> {
        let mut actors = self.inner.actors.lock().expect("actors");
        if let Some(tx) = actors.get(id)
            && !tx.is_closed()
        {
            return Some(tx.clone());
        }
        let card = self.inner.store.card(id)?;
        let tx = actor::spawn(self.clone(), card);
        actors.insert(id.clone(), tx.clone());
        Some(tx)
    }

    pub fn send(&self, id: &ThreadId, msg: Msg) -> bool {
        // The scheduler and internal wake producers supply their own oneshot
        // instead of calling ask. Relay only after the same durable receipt.
        if matches!(
            msg,
            Msg::Input(..) | Msg::Wake(..) | Msg::FreshSessionInput(..)
        ) && self.hub_managed()
            && self.is_bot_conversation(id)
        {
            type Remake = fn(actor::NewInput, actor::Reply<actor::InputAck>) -> Msg;
            let (input, reply, remake): (_, _, Remake) = match msg {
                Msg::Input(input, reply) => (input, reply, Msg::Input),
                Msg::Wake(input, reply) => (input, reply, Msg::Wake),
                Msg::FreshSessionInput(input, reply) => (input, reply, Msg::FreshSessionInput),
                _ => unreachable!("checked input or wake"),
            };
            let Ok(answer) = commands::ask_send(self, id, move |tx| remake(input, tx), |_| {})
            else {
                return false;
            };
            self.track(&tokio::spawn(async move {
                let _ = reply.send(answer.await);
            }));
            return true;
        }
        self.enqueue_actor(id, msg)
    }

    pub(super) fn enqueue_actor(&self, id: &ThreadId, msg: Msg) -> bool {
        self.actor(id).is_some_and(|tx| {
            if let Msg::TracedInput(_, _, trace) | Msg::UiInput(_, _, _, Some(trace)) = &msg {
                trace.mark("mailbox_enqueue_attempt");
            }
            tx.send(msg).is_ok()
        })
    }

    /// Send to a thread's actor only if it is already running (never spawns one).
    pub fn send_if_live(&self, id: &ThreadId, msg: Msg) -> bool {
        let tx = self
            .inner
            .actors
            .lock()
            .expect("actors")
            .get(id)
            .filter(|tx| !tx.is_closed())
            .cloned();
        tx.is_some_and(|tx| tx.send(msg).is_ok())
    }

    /// Re-send a thread's card with its UI fields served again (`unread` after `mark_read`),
    /// under the thread's publish lock and read from the store inside it: a thread deleted
    /// meanwhile publishes nothing, so a refresh never follows its `CardRemoved` (lane E).
    pub fn publish_refreshed(&self, id: &ThreadId) -> bool {
        // Warm the unread cache first: serve() reads the log only when the thread's newest-news
        // seq is not cached, and that read must not happen under the publish lock.
        if let Some(card) = self.inner.store.card(id) {
            let _ = crate::bot::attention::serve(self, card);
        }
        let order = self.publish_order(id);
        let _ordered = goat2_thread_store::lock_off_async_workers(&order).expect("publish order");
        let Some(card) = self.inner.store.card(id) else {
            return false;
        };
        let card = self.with_fence(crate::bot::attention::serve(self, card));
        let _ = self
            .inner
            .cards_tx
            .send(CardUpdate::Refreshed(Arc::new(card)));
        true
    }

    /// [Host::publish_refreshed] for many threads as one update. Publish locks are only tried here: a
    /// thread move holds one while it waits for another. A busy thread follows alone, once all are free.
    pub fn publish_refreshed_many(&self, ids: &[ThreadId]) {
        for card in ids.iter().filter_map(|id| self.inner.store.card(id)) {
            let _ = crate::bot::attention::serve(self, card);
        }
        let orders: Vec<_> = ids.iter().map(|id| self.publish_order(id)).collect();
        let (mut held, mut busy, mut cards) = (Vec::new(), Vec::new(), Vec::new());
        for (id, order) in ids.iter().zip(&orders) {
            let Ok(guard) = order.try_lock() else {
                busy.push(id);
                continue;
            };
            held.push(guard);
            if let Some(card) = self.inner.store.card(id) {
                // From memory only: a log scan never runs under the locks.
                match crate::bot::attention::serve_snapshot(self, card) {
                    (card, false) => cards.push(Arc::new(self.with_fence(card))),
                    (_, true) => busy.push(id),
                }
            }
        }
        if let Some(update) = CardUpdate::refreshed(cards) {
            let _ = self.inner.cards_tx.send(update);
        }
        drop(held);
        for id in busy {
            self.publish_refreshed(id);
        }
    }

    /// Re-publish a thread's card after its PR links or watch state changed (without advancing
    /// `cardSeq`), marking read-refresh state so resuming subscribers see the updated card.
    pub fn refresh_pr_card(&self, id: &ThreadId) {
        self.note_read_refreshed(std::slice::from_ref(id));
        self.publish_refreshed(id);
    }

    /// Synchronize one thread's branch PR discovery and open linked PR snapshots immediately.
    pub async fn sync_thread_prs(&self, id: &ThreadId, refresh: bool) -> Result<bool, String> {
        pr_sync::sync_thread_now(self, id, refresh).await
    }

    /// Run one bounded-concurrency headless PR sync sweep immediately.
    pub async fn sweep_pr_sync(&self, refresh: bool) -> usize {
        pr_sync::sweep_once(self, refresh).await
    }

    /// Run one pull request watch polling sweep immediately.
    pub async fn sweep_pr_watch(&self) -> Result<(), String> {
        pr_watch::sweep(self).await
    }

    /// Delete a thread from the store under the thread's publish lock, so no write of it is
    /// broadcast after the deletion. The card removal reaches `cards_tx` through the store's card
    /// channel ([card_forward]), in cardSeq order with every other card. The thread's board is
    /// closed first, and on Windows its files being streamed too: an open file in the thread's
    /// folder keeps the folder there (#7234).
    pub(crate) fn delete_published(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        // Looks through an older chat now: that writes to its log, which needs the order below.
        let held = goat2_thread_store::off_async_workers(|| self.workspace_data_of(id));
        let board = self.board();
        let closed = match goat2_thread_store::off_async_workers(|| board.close_for_delete(id)) {
            Ok(closed) => closed,
            Err(err) => return (None, Err(crate::store::StoreError::Io(err))),
        };
        let order = self.publish_order(id);
        let _ordered = goat2_thread_store::lock_off_async_workers(&order).expect("publish order");
        // Read again under the order: nothing is added between this and the delete.
        let now = (self.inner.store.fold(id)).and_then(|f| f.google_workspace_connectors);
        let held = held.map(|held| held.into_iter().chain(now.into_iter().flatten()).collect());
        if self.inner.store.card(id).is_some() && self.leave_workspace_data(id, held).is_err() {
            let why = "its Google Workspace mark could not be saved";
            return (None, Err(std::io::Error::other(why).into()));
        }
        #[cfg(test)]
        if FAIL_PUBLISHED_DELETE
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .remove(id)
        {
            assert!(
                self.inner
                    .screen
                    .cell_journals()
                    .fenced_threads()
                    .unwrap()
                    .iter()
                    .any(|thread| thread == id.as_str())
            );
            return (
                None,
                Err(crate::store::StoreError::Io(std::io::Error::other(
                    "injected published delete failure",
                ))),
            );
        }
        goat2_host_kit::streamed_file::end_for_thread(&self.inner.opts.data_dir, id.as_str());
        let (seq, result) = self.inner.store.delete_seq(id);
        if seq.is_some() {
            let parked = board.thread_deleted(id, closed);
            super::actor::board_wake::board_deleted(self, id.clone(), parked);
            if let Ok(mut qs) = self.inner.held_queues.lock() {
                let _ = qs.forget(&self.inner.opts.data_dir, id);
            }
            crate::bot::attention::forget(self, id);
        }
        (seq, result)
    }

    #[cfg(test)]
    pub(crate) fn fail_next_published_delete(id: &ThreadId) {
        FAIL_PUBLISHED_DELETE
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(id.clone());
    }

    pub fn is_queue_held(&self, id: &ThreadId) -> bool {
        self.inner
            .held_queues
            .lock()
            .ok()
            .is_some_and(|store| store.is_held(id))
    }

    /// Read the sidecar pair under one lock. A transfer must never substitute
    /// an unheld queue or the log sequence when the lock is unavailable.
    pub fn queue_control(&self, id: &ThreadId) -> std::io::Result<(bool, u64)> {
        let store = self
            .inner
            .held_queues
            .lock()
            .map_err(|_| std::io::Error::other("queue store unavailable"))?;
        Ok((store.is_held(id), store.current_revision(id, 0)))
    }

    /// Called under the Hub install barrier before publishing the new threads.
    pub fn restore_queue_controls(&self, queues: &[(ThreadId, bool, u64)]) -> std::io::Result<()> {
        self.inner
            .held_queues
            .lock()
            .map_err(|_| std::io::Error::other("queue store unavailable"))?
            .restore_queues(&self.inner.opts.data_dir, queues)
    }

    pub fn queue_revision(&self, id: &ThreadId) -> u64 {
        let applied_seq = self.inner.store.card(id).map_or(0, |card| card.applied_seq);
        self.inner
            .held_queues
            .lock()
            .ok()
            .map_or(applied_seq, |store| store.current_revision(id, applied_seq))
    }

    pub fn queue_snapshot(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadQueueSnapshot> {
        let card = self.inner.store.card(id)?;
        let fold = self.inner.store.fold(id).unwrap_or_default();
        let (held, rev) =
            self.inner
                .held_queues
                .lock()
                .ok()
                .map_or((false, card.applied_seq), |store| {
                    (
                        store.is_held(id),
                        store.current_revision(id, card.applied_seq),
                    )
                });
        Some(
            goat2_host_ports::core::queue_revision::build_queue_snapshot(
                id.clone(),
                rev,
                held,
                &fold,
            ),
        )
    }

    pub(crate) fn set_queue_held(&self, id: &ThreadId, held: bool) {
        let applied_seq = self.inner.store.card(id).map_or(0, |card| card.applied_seq);
        let changed = match self.inner.held_queues.lock() {
            Ok(mut store) => match store.set_held(&self.inner.opts.data_dir, id, held, applied_seq)
            {
                Ok((changed, _)) => changed,
                Err(err) => {
                    tracing::warn!(thread = %id, held, %err, "could not persist held queue state");
                    false
                }
            },
            Err(_) => false,
        };
        if changed {
            self.refresh_overlay_card(id);
        }
    }

    /// Retire a deleted thread's actor (`tx`, the one that took [Msg::Delete]) once the store
    /// delete is done or failed. One step under the actors lock: its map entry goes (only if it is
    /// still this actor, never a newer one) and only then is it told to end, so no command can see
    /// its closed mailbox while the entry still names it. After a failed delete the card is still
    /// there and the next command spawns a fresh actor for it.
    pub(crate) fn retire_actor(&self, id: &ThreadId, tx: &mpsc::UnboundedSender<Msg>) {
        let mut actors = self.inner.actors.lock().expect("actors");
        if actors
            .get(id)
            .is_some_and(|current| current.same_channel(tx))
        {
            actors.remove(id);
        }
        let _ = tx.send(Msg::Forget);
    }

    /// After a thread was deleted from the store (its actor already retired by
    /// [Host::retire_actor]): drop what the host kept for it (its runtime row, session entry, live
    /// subscriptions, publish lock and agent tokens). A later message for the id finds no card and
    /// spawns nothing.
    pub(crate) fn forget_thread(&self, id: &ThreadId) {
        self.stream_clear(id);
        {
            let mut fences = self.inner.fences.lock().unwrap_or_else(|e| e.into_inner());
            if fences
                .get(id)
                .is_some_and(|fence| Arc::strong_count(fence) == 1)
            {
                fences.remove(id);
            }
        }
        self.inner.runtime.lock().expect("runtime").remove(id);
        self.inner.sessions.lock().expect("sessions").remove(id);
        self.inner.live.lock().expect("live").remove(id);
        self.inner.mesh.remote_dispatch().lines.forget(id);
        self.inner
            .publish_order
            .threads
            .lock()
            .expect("publish order")
            .remove(id);
        self.revoke_tokens(id);
        self.inner.forge.project_scripts().forget_thread(id);
        self.inner.forge.host().forget_thread_prs(id);
        self.notify_secret_request(id);
    }

    /// Read the observed check state (`runAsCheck`) for a thread's completed run.
    pub fn observed_check(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> crate::projects::ObservedCheckState {
        self.inner
            .forge
            .project_scripts()
            .read_observed_check_state(thread_id, run_id)
    }

    /// Subscribe to the providers list; the first subscription starts the initial probes, whose list
    /// is out within `refresh_answer_within` even when a check hangs (#5517, initial_refresh).
    pub(crate) fn providers_subscribe(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        let rx = self.inner.providers.subscribe();
        if self.inner.providers.claim_initial_probe() {
            let host = self.clone();
            let probes = tokio::spawn(async move {
                let opts = &host.inner.opts;
                let (answer, busy) = (opts.refresh_answer_within, opts.refresh_busy_within);
                host.inner
                    .providers
                    .initial_refresh(&host, answer, busy)
                    .await;
            });
            self.track(&probes);
        }
        rx
    }

    /// The providers list for a caller that needs it now (agent paths, CLI control): starts the
    /// initial probes when nothing subscribed yet (a headless host has no UI that would) and waits
    /// up to `within` for a list whose every check is in (#5517: the first list can be out with a slow
    /// check's placeholder), then answers what it has. `None` while no list was published yet.
    pub async fn providers_ready(
        &self,
        within: std::time::Duration,
    ) -> crate::providers::ProviderList {
        let mut rx = self.providers_subscribe();
        let settled = |list: &crate::providers::ProviderList| {
            list.as_deref().is_some_and(crate::providers::list_settled)
        };
        match tokio::time::timeout(within, rx.wait_for(settled)).await {
            Ok(Ok(list)) => list.clone(),
            _ => self.inner.providers.current(),
        }
    }
}

/// A fence map this size or more is swept when it doubles ([Host::fence_lock]).
const FENCE_SWEEP_MIN: usize = 64;

/// The host's tracked task handles ([Host::track]), aborted on shutdown. Finished handles are
/// dropped whenever `kept` doubles past `SWEEP_MIN`, bounding memory to live tasks while keeping
/// monotonic tracking numbers for test helpers.
#[derive(Default)]
pub(crate) struct TrackedTasks {
    /// (tracking number, handle), oldest first.
    kept: Vec<(usize, tokio::task::AbortHandle)>,
    tracked: usize,
}

impl TrackedTasks {
    const SWEEP_MIN: usize = 64;

    pub(crate) fn push(&mut self, task: tokio::task::AbortHandle) {
        if self.kept.len() >= Self::SWEEP_MIN && self.kept.len().is_power_of_two() {
            self.kept.retain(|(_, task)| !task.is_finished());
        }
        self.kept.push((self.tracked, task));
        self.tracked += 1;
    }

    /// Every handle still kept, for shutdown; tracking numbers go on from where they were.
    pub(crate) fn drain(&mut self) -> Vec<tokio::task::AbortHandle> {
        self.kept.drain(..).map(|(_, task)| task).collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn tracked(&self) -> usize {
        self.tracked
    }

    #[cfg(any(test, feature = "test-support"))]
    fn kept(&self) -> usize {
        self.kept.len()
    }

    /// Kept handles of the tasks tracked from number `from` on (a dropped one had finished).
    #[cfg(any(test, all(feature = "test-support", unix)))]
    fn since(&self, from: usize) -> impl Iterator<Item = &tokio::task::AbortHandle> {
        self.kept
            .iter()
            .filter(move |(n, _)| *n >= from)
            .map(|(_, task)| task)
    }
}

#[cfg(test)]
#[path = "host_threads_tests.rs"]
mod tests;
