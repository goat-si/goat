//! Per-thread plumbing on [Host]: fences, interrupts, keys, tracked tasks, actors, PR sync, published
//! deletes, held queues and provider readiness; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

impl Host {
    pub(crate) fn fence_lock(&self, id: &ThreadId) -> Arc<tokio::sync::Mutex<()>> {
        self.inner
            .fences
            .lock()
            .expect("fences")
            .entry(id.clone())
            .or_default()
            .clone()
    }

    /// Ask an existing thread actor to stop its warm idle engine session before restoring or
    /// rebinding its worktree. Returns `Err(())` if the actor is busy.
    pub(crate) async fn stop_idle_session_for_workspace(&self, id: &ThreadId) -> Result<(), ()> {
        self.stop_idle_session_for_workspace_generation(id, None)
            .await
    }

    pub(crate) async fn stop_idle_session_for_workspace_generation(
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
    pub(crate) async fn interrupt_thread_with_ceiling(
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
    pub(crate) async fn organize_with_ceiling(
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

    /// The host's keyed-record store: MCP keyed outcomes and the [crate::mcp::keys::KeyDomain]s
    /// (one file, one privacy check, one prune), opened on first use and kept for this host
    /// start; an open that failed is tried again on the next use.
    pub(crate) fn keys(&self) -> crate::mcp::keys::KeysHandle {
        use crate::mcp::keys::{Keys, KeysHandle, open_handle_explained};
        let mut cached = self.inner.keys.lock().expect("keys");
        // A store that could not be opened (no data dir yet, a passing filesystem error) is
        // tried again on the next use; until then keyed calls are refused (review P2).
        if let Some(handle) = cached
            .as_ref()
            .filter(|h| !matches!(h.0, Keys::Unavailable))
        {
            if let Some(store) = handle.durable() {
                store.ensure_pruning();
            }
            return handle.clone();
        }
        let (handle, refusal): (KeysHandle, _) =
            open_handle_explained(Some(self.inner.opts.data_dir.clone()));
        self.report_keys_refusal(refusal);
        *cached = Some(handle.clone());
        handle
    }

    /// Reports a refused keys store in the host's diagnostics log, once per reason (the store
    /// is tried again on every keyed call): keyed calls are refused until the person acts.
    fn report_keys_refusal(&self, refusal: Option<String>) {
        let mut last = self.inner.keys_refusal.lock().expect("keys refusal");
        let Some(reason) = refusal else {
            *last = None;
            return;
        };
        if last.as_deref() == Some(reason.as_str()) {
            return;
        }
        if let Some(diag) = self.diagnostics() {
            diag.host_log().record(
                crate::diagnostics::HostLogLevel::Warn,
                "mcp_keys",
                "keyed MCP calls are refused: the keyed-outcome store could not be opened privately",
                Some(serde_json::json!({ "reason": reason })),
            );
        }
        *last = Some(reason);
    }

    pub(crate) fn track(&self, task: &tokio::task::JoinHandle<()>) {
        self.inner
            .tasks
            .lock()
            .expect("tasks")
            .push(task.abort_handle());
    }

    /// How many tasks were tracked so far (tests: mark before a step that spawns some).
    #[cfg(test)]
    pub(crate) fn tracked_tasks(&self) -> usize {
        self.inner.tasks.lock().expect("tasks").len()
    }

    /// Aborts every task tracked after the first `from` (tests: a task stopped before it ran).
    #[cfg(all(test, unix))]
    pub(crate) fn abort_tracked_since(&self, from: usize) {
        for task in &self.inner.tasks.lock().expect("tasks")[from..] {
            task.abort();
        }
    }

    /// Whether every task tracked after the first `from` has finished.
    #[cfg(test)]
    pub(crate) fn tracked_finished_since(&self, from: usize) -> bool {
        self.inner.tasks.lock().expect("tasks")[from..]
            .iter()
            .all(|task| task.is_finished())
    }

    /// The actor mailbox for a thread, spawning the actor if needed. `None` if the thread is
    /// not in the store.
    pub(crate) fn actor(&self, id: &ThreadId) -> Option<mpsc::UnboundedSender<Msg>> {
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

    pub(crate) fn send(&self, id: &ThreadId, msg: Msg) -> bool {
        self.actor(id).is_some_and(|tx| {
            if let Msg::TracedInput(_, _, trace) = &msg {
                trace.mark("mailbox_enqueue_attempt");
            }
            tx.send(msg).is_ok()
        })
    }

    /// Send to a thread's actor only if it is already running (never spawns one).
    pub(crate) fn send_if_live(&self, id: &ThreadId, msg: Msg) -> bool {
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
    pub(crate) fn publish_refreshed(&self, id: &ThreadId) -> bool {
        // Warm the unread cache first: serve() reads the log only when the thread's newest-news
        // seq is not cached, and that read must not happen under the publish lock.
        if let Some(card) = self.inner.store.card(id) {
            let _ = crate::bot::attention::serve(self, card);
        }
        let order = self.publish_order(id);
        let _ordered = order.lock().expect("publish order");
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

    /// Re-publish a thread's card after its PR links or watch state changed (without advancing
    /// `cardSeq`), marking read-refresh state so resuming subscribers see the updated card.
    pub(crate) fn refresh_pr_card(&self, id: &ThreadId) {
        self.note_read_refreshed(id);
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
    /// channel ([card_forward]), in cardSeq order with every other card.
    pub(crate) fn delete_published(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        let order = self.publish_order(id);
        let _ordered = order.lock().expect("publish order");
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
        let (seq, result) = self.inner.store.delete_seq(id);
        if seq.is_some() {
            self.set_queue_held(id, false);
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

    pub(crate) fn is_queue_held(&self, id: &ThreadId) -> bool {
        self.inner
            .held_queues
            .lock()
            .expect("held queues")
            .contains(id)
    }

    pub(crate) fn set_queue_held(&self, id: &ThreadId, held: bool) {
        let mut set = self.inner.held_queues.lock().expect("held queues");
        let changed = if held {
            set.insert(id.clone())
        } else {
            set.remove(id)
        };
        if !changed {
            return;
        }
        if let Err(err) = save_held_queues(&self.inner.opts.data_dir, &set) {
            tracing::warn!(thread = %id, held, %err, "could not persist held queue state");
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
        self.inner.runtime.lock().expect("runtime").remove(id);
        self.inner.sessions.lock().expect("sessions").remove(id);
        self.inner.live.lock().expect("live").remove(id);
        self.inner
            .publish_order
            .lock()
            .expect("publish order")
            .remove(id);
        self.revoke_tokens(id);
        self.inner.project_scripts.forget_thread(id);
        self.inner.forge.forget_thread_prs(id);
        self.notify_secret_request(id);
    }

    /// Read the observed check state (`runAsCheck`) for a thread's completed run.
    pub fn observed_check(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> crate::projects::ObservedCheckState {
        self.inner
            .project_scripts
            .read_observed_check_state(thread_id, run_id)
    }

    /// Subscribe to the providers list; the first subscription starts the initial probes.
    pub(crate) fn providers_subscribe(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::providers::ProviderList> {
        let rx = self.inner.providers.subscribe();
        if self.inner.providers.claim_initial_probe() {
            let host = self.clone();
            let probes = tokio::spawn(async move {
                let _ = host.inner.providers.refresh(&host, None).await;
            });
            self.track(&probes);
        }
        rx
    }

    /// The providers list for a caller that needs it now (agent paths, CLI control): starts the
    /// initial probes when nothing subscribed yet (a headless host has no UI that would) and
    /// waits up to `within` for the first list. `None` while the first probes are still running.
    pub(crate) async fn providers_ready(
        &self,
        within: std::time::Duration,
    ) -> crate::providers::ProviderList {
        let mut rx = self.providers_subscribe();
        match tokio::time::timeout(within, rx.wait_for(Option::is_some)).await {
            Ok(Ok(list)) => list.clone(),
            _ => self.inner.providers.current(),
        }
    }
}
