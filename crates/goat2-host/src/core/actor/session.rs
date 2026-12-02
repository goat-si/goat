use std::time::Instant;

use goat2_contracts::{
    InputId, InputSource, LogEvent, RequestId, RequestKind, RequestOutcome, RunOutcome, ThreadKind,
};

use super::Actor;
use super::msg::{Msg, Refusal};
use super::phase::{
    AUTH_REPROBE_EVERY, ActorPhase, CONTINUATION_PREFIX, InterruptedBy,
    SESSION_REQUEST_ITEM_PREFIX, StoppingTransition, TUI_HOLDS, TUI_OPEN_FAILED, TUI_RECHECK,
    TUI_WAITS_FOR_WORK, fenced_refusal, switch_blocker,
};
use crate::api::Reason;
use crate::engine::{EngineError, ProgramStatus, RequestAnswer};
use crate::terminal::TerminalInfo;
use crate::util::new_id;

impl Actor {
    /// Try the queue again when one of this host's terminals finishes, or after
    /// [TUI_RECHECK] when the core is offline or an event was missed. One waiter per thread.
    pub(super) fn arm_tui_wait(&mut self, mut released: tokio::sync::watch::Receiver<u64>) {
        if self.tui.wait_armed {
            return;
        }
        self.tui.wait_armed = true;
        // The waiter holds only a weak mailbox sender, never the actor or the host. The actor
        // keeps its own strong sender, so this does not decide when the actor ends (shutdown
        // aborts it); once the actor is dropped the upgrade fails and the waiter just ends.
        let tx = self.tx.downgrade();
        tokio::spawn(async move {
            let finished = async {
                if released.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            let _ = tokio::time::timeout(TUI_RECHECK, finished).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Msg::TuiReleased);
            }
        });
    }

    pub(super) async fn check_tui_free(&mut self) -> Result<(), Refusal> {
        if !self.tui.check_needed {
            return Ok(());
        }
        match self.host.inner.terminals.tui_holds(self.id.as_str()).await {
            Ok(false) => {
                self.tui.check_needed = false;
                Ok(())
            }
            Ok(true) => Err(Refusal::passing(Reason::NotAllowed, TUI_HOLDS)),
            Err(_) => Err(Refusal::passing(
                Reason::NotAvailable,
                "Could not verify that the session's terminal UI has closed. Try again when the terminal core is available.",
            )),
        }
    }

    pub(super) async fn open_tui(&mut self, size: (u16, u16)) -> Result<TerminalInfo, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        self.prune_ended_subagents();
        if !self.phase.is_idle()
            || self.session.pending_starts != 0
            || !self.pending().is_empty()
            || !self.session.live_subagents.is_empty()
            || !self.session.session_requests.is_empty()
        {
            return Err(Refusal::passing(Reason::NotAllowed, TUI_WAITS_FOR_WORK));
        }
        self.check_tui_free().await?;
        let card = self
            .host
            .inner
            .store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        let native = card.engine_ref.ok_or_else(|| {
            Refusal::new(
                Reason::NotAllowed,
                "Send a message in this thread to create an engine session first.",
            )
        })?;
        // Until stop_session below nothing was sent or written, so the not_available refusals
        // up to there are passing (P3-T). terminal_resume may lay out the instance's home and
        // read launch-argument files first: repeating that is harmless. Whether an engine has a
        // terminal UI is its factory's answer (Unsupported), not a list kept here.
        let unsupported = || {
            Refusal::passing(
                Reason::NotAvailable,
                "This engine has no terminal UI to resume",
            )
        };
        if native.id.is_empty() || native.id.starts_with('-') || native.id.contains('\0') {
            return Err(Refusal::passing(
                Reason::NotAvailable,
                "The engine session has no usable native ID.",
            ));
        }
        if !tokio::fs::metadata(&card.engine.cwd)
            .await
            .is_ok_and(|meta| meta.is_dir())
        {
            return Err(Refusal::passing(
                Reason::NotAvailable,
                "The thread's working directory is unavailable.",
            ));
        }
        let (factory, target, _) = self
            .host
            .inner
            .providers
            .factory_for_start(card.engine.provider_instance_id.as_str())
            .map_err(|message| Refusal::passing(Reason::NotAvailable, message))?;
        // An instance home may be materialized and launch-argument files read: off the runtime.
        let engine = card.engine.clone();
        let launch =
            tokio::task::spawn_blocking(move || factory.terminal_resume(&target, &native, &engine))
                .await
                .map_err(|_| {
                    Refusal::passing(
                        Reason::NotAvailable,
                        "Could not prepare the provider instance's terminal UI.",
                    )
                })?
                .map_err(|err| match err {
                    EngineError::Unsupported(_) => unsupported(),
                    // The engine's fixed text for the person (Pi off full access).
                    EngineError::NotAllowed(message) => {
                        Refusal::passing(Reason::NotAllowed, message)
                    }
                    _ => Refusal::passing(
                        Reason::NotAvailable,
                        "Could not prepare the provider instance's terminal UI.",
                    ),
                })?;
        self.stop_session("handing off to terminal UI").await;
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        self.tui.check_needed = true;
        self.host
            .inner
            .terminals
            .open_tui(self.id.as_str(), &card.engine.cwd, size, launch)
            .await
            .map_err(|_| Refusal::new(Reason::NotAvailable, TUI_OPEN_FAILED))
    }

    /// Re-probe this thread's provider instance in a task, at most once per
    /// [AUTH_REPROBE_EVERY]: a probe can start the provider's CLI, and an engine may repeat
    /// AuthRequired.
    pub(super) fn reprobe_provider(&mut self) {
        if self
            .session
            .auth_reprobed_at
            .is_some_and(|at| at.elapsed() < AUTH_REPROBE_EVERY)
        {
            return;
        }
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        self.session.auth_reprobed_at = Some(Instant::now());
        let instance = card.engine.provider_instance_id.to_string();
        let host = self.host.clone();
        let task = tokio::spawn(async move {
            let _ = host.inner.providers.refresh(&host, Some(&instance)).await;
        });
        self.host.track(&task);
    }

    /// Sign-ins left open by an engine session that no longer exists (a host restart, or a fenced
    /// write): the engine that asked is gone, so they close (both runless session sign-ins and
    /// preserved failed-turn sign-ins).
    pub(super) fn close_stale_session_signins(&mut self) {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let stale: Vec<RequestId> = fold
            .open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Signin)
            .map(|r| r.request_id.clone())
            .collect();
        let events = self.close_signins(&stale, "the engine that asked has stopped");
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// Runless engine requests and queued continuations left by an engine session that no
    /// longer exists (a host restart): the engine that held them is gone. Requests close; the
    /// continuations are dropped, never sent as a fresh prompt.
    pub(super) async fn close_stale_session_work(&mut self) {
        let Some(fold) = self.host.inner.store.fold(&self.id) else {
            return;
        };
        let stale: Vec<RequestId> = fold
            .open_requests
            .iter()
            .filter(|r| {
                r.run_id.is_none()
                    && r.item_id
                        .as_ref()
                        .is_some_and(|i| i.as_str().starts_with(SESSION_REQUEST_ITEM_PREFIX))
            })
            .map(|r| r.request_id.clone())
            .collect();
        let events = self.close_signins(&stale, "the engine that asked has stopped");
        if !events.is_empty() {
            self.append(events);
        }
        // System inputs still queued, or held behind a resend request (a continuation run cut
        // off between run.started and the engine's answer): a continuation among them must
        // never run, since a resend or a start would send it as a fresh prompt.
        let system: Vec<InputId> = fold
            .queued_inputs
            .iter()
            .chain(fold.held_inputs.iter().flat_map(|h| h.inputs.iter()))
            .filter(|q| q.source == InputSource::System)
            .map(|q| q.input_id.clone())
            .collect();
        if system.is_empty() {
            return;
        }
        // Queued inputs do not keep their clientRequestId: read it from the log once.
        let store = self.host.inner.store.clone();
        let id = self.id.clone();
        let read = tokio::task::spawn_blocking(move || store.read_after(&id, 0)).await;
        let Ok(Ok(lines)) = read else {
            // Unknown which system inputs are continuations: hold the queue so none runs as a
            // prompt; the person's next message releases it.
            tracing::error!(thread = %self.id, "could not read the log to find stale continuations: queue held");
            self.set_held(true);
            return;
        };
        let continuations: Vec<InputId> = lines
            .iter()
            .filter_map(|l| match &l.event {
                LogEvent::InputAccepted(a)
                    if a.client_request_id.starts_with(CONTINUATION_PREFIX)
                        && system.contains(&a.input_id) =>
                {
                    Some(a.input_id.clone())
                }
                _ => None,
            })
            .collect();
        for held in &fold.held_inputs {
            if !held.inputs.is_empty()
                && held
                    .inputs
                    .iter()
                    .all(|q| continuations.contains(&q.input_id))
            {
                self.drop_resend(&held.run_id, "an engine continuation is never resent");
            }
        }
        self.cancel_queued(&continuations);
    }

    /// G16 [Msg::SwitchProvider]: moves a started thread to another provider instance through a
    /// context handoff. Consecutive switches before a turn runs (A -> B -> C or A -> B -> A)
    /// supersede the pending handoff. For regular threads a switch during an active run cleanly
    /// interrupts/stops the run first so `handoff_pending` and `TurnItemBody::Handoff` never
    /// wedge. Bot threads (`defer_if_busy: true`) instead defer a switch made while a run is
    /// active, so running work finishes on its original model and the next turn starts on the
    /// new provider.
    pub(super) async fn switch_provider(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        defer_if_busy: bool,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> Result<(), Refusal> {
        let store = self.host.inner.store.clone();
        let card = store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if defer_if_busy {
            let fold = store
                .fold(&self.id)
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
            if card.engine.provider_instance_id == selection.instance_id {
                self.session.deferred_bot_switch = None;
                if card.engine.model_selection != selection {
                    self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                        goat2_contracts::ThreadChanged {
                            model_selection: Some(selection),
                            ..Default::default()
                        },
                    ))])?;
                }
                return Ok(());
            }
            if fold.counters.inputs == 0 && fold.counters.runs == 0 && card.engine_ref.is_none() {
                self.session.deferred_bot_switch = None;
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(selection.clone()),
                        provider_instance_id: Some(selection.instance_id),
                        ..Default::default()
                    },
                ))])?;
                return Ok(());
            }
            let busy = !self.phase.is_idle()
                || !self.fork.holds.is_empty()
                || switch_blocker(&fold, false).is_some()
                || (self.session.live.is_none() && switch_blocker(&fold, true).is_some());
            if busy {
                self.session.deferred_bot_switch = Some(selection);
                return Ok(());
            }
            self.session.deferred_bot_switch = None;
            return self.write_switch(selection, None, None).await;
        }
        // Workspace preparation is an explicit non-idle phase (H1): reject switches until ready.
        if matches!(self.phase, ActorPhase::Preparing) {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "The thread workspace is being prepared; switch providers once it is ready.",
            ));
        }
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        if card.engine.provider_instance_id == selection.instance_id {
            if runtime_mode.is_some() || follow_up_mode.is_some() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        runtime_mode,
                        follow_up_mode,
                        ..Default::default()
                    },
                ))])?;
            }
            return Ok(());
        }
        let fold = store
            .fold(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if !self.fork.holds.is_empty() {
            // A fork is copying the head; the source keeps its provider until the copy is done.
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "The thread is being forked; switch providers once the fork is made.",
            ));
        }
        // Check non-running blockers BEFORE stopping an active run so a resend hold never causes
        // a gratuitous interrupt.
        if !fold.held_inputs.is_empty()
            || fold
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
        {
            return Err(Refusal::new(
                Reason::InvalidRequest,
                "Resend or drop the unconfirmed message before switching providers.",
            ));
        }
        if !fold.pending_steers.is_empty() {
            return Err(Refusal::new(
                Reason::ThreadRunning,
                "A steer is currently in flight; switch providers once it settles.",
            ));
        }
        // Cleanly stop any in-flight start or active run before writing `provider.switched`,
        // deferring `maybe_start()` until after the switch is durable so queued work starts on
        // the new provider with the handoff context.
        match self.phase {
            ActorPhase::Idle => {}
            ActorPhase::Preparing => unreachable!("rejected above"),
            ActorPhase::Fenced(_) => return Err(fenced_refusal()),
            ActorPhase::Deleted { .. } => {
                return Err(Refusal::new(Reason::ThreadNotFound, "thread not found"));
            }
            ActorPhase::WaitingPermit(_) | ActorPhase::StartingProcess(_) => {
                self.queue.start_only = None;
                match std::mem::replace(&mut self.phase, ActorPhase::Idle) {
                    ActorPhase::WaitingPermit(waiting) => {
                        drop(waiting);
                        self.host.inner.sched.withdraw(&self.id);
                    }
                    ActorPhase::StartingProcess(starting) => {
                        drop(starting);
                        self.session.pgen += 1;
                        self.host.revoke_tokens(&self.id);
                    }
                    _ => unreachable!("matched WaitingPermit or StartingProcess"),
                }
                self.withdraw_starts();
            }
            ActorPhase::StartingTurn(_) | ActorPhase::Running(_) | ActorPhase::Stopping(_) => {
                let transition = self.transition_to_stopping(
                    false,
                    Some(InterruptedBy {
                        reason: Some("provider switched".to_owned()),
                        stopped_by: Some(goat2_contracts::StoppedBy::Person),
                    }),
                    true,
                );
                self.stop_screen().await;
                self.host.running_items_clear(&self.id);
                if let StoppingTransition::NewlyStopping {
                    turn_id: Some(turn_id),
                    ..
                } = transition
                    && let Some(s) = &self.session.live
                {
                    let _ = s.session.interrupt(&turn_id).await;
                }
                if self.session.live.is_some() {
                    self.stop_session("provider switched").await;
                }
                self.finish_run_inner(
                    RunOutcome::Interrupted,
                    Some("provider switched".to_owned()),
                    false,
                )
                .await;
            }
        }
        let result = self
            .write_switch(selection, runtime_mode, follow_up_mode)
            .await;
        self.maybe_start();
        self.try_settle_after().await;
        result
    }

    /// Apply a bot provider switch deferred while the thread was busy. Returns `true` when a
    /// switch or same-provider model change was applied.
    pub(super) async fn apply_deferred_bot_switch(&mut self) -> bool {
        let Some(selection) = self.session.deferred_bot_switch.clone() else {
            return false;
        };
        if !self.phase.is_idle() || !self.fork.holds.is_empty() {
            return false;
        }
        let store = self.host.inner.store.clone();
        let Some(card) = store.card(&self.id) else {
            self.session.deferred_bot_switch = None;
            return false;
        };
        let Some(fold) = store.fold(&self.id) else {
            self.session.deferred_bot_switch = None;
            return false;
        };
        if card.engine.provider_instance_id == selection.instance_id {
            self.session.deferred_bot_switch = None;
            if card.engine.model_selection != selection {
                let _ = self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        model_selection: Some(selection),
                        ..Default::default()
                    },
                ))]);
            }
            return true;
        }
        if (card.kind != ThreadKind::Bot && fold.pending_handoff.is_some())
            || switch_blocker(&fold, false).is_some()
        {
            return false;
        }
        if fold.counters.inputs == 0 && fold.counters.runs == 0 && card.engine_ref.is_none() {
            self.session.deferred_bot_switch = None;
            let _ = self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(selection.clone()),
                    provider_instance_id: Some(selection.instance_id),
                    ..Default::default()
                },
            ))]);
            return true;
        }
        if !self
            .host
            .inner
            .providers
            .instance(selection.instance_id.as_str())
            .is_some_and(|i| i.enabled)
        {
            tracing::warn!(
                thread = %self.id,
                target = %selection.instance_id,
                "deferred bot provider switch dropped: target provider is no longer enabled"
            );
            self.session.deferred_bot_switch = None;
            return false;
        }
        match self.write_switch(selection.clone(), None, None).await {
            Ok(()) => {
                self.session.deferred_bot_switch = None;
                true
            }
            Err(refusal) => {
                tracing::warn!(
                    thread = %self.id,
                    target = %selection.instance_id,
                    reason = %refusal.code.as_str(),
                    message = %refusal.message,
                    "deferred bot provider switch waiting for blocker to clear"
                );
                false
            }
        }
    }

    /// Write `provider.switched` (C5-24): the old instance's session ends first, so the next run
    /// starts on the new instance; the handoff stays pending until that run delivers it (H2).
    /// Consecutive switches before delivery supersede the pending handoff cleanly.
    pub(super) async fn write_switch(
        &mut self,
        selection: goat2_contracts::ModelSelection,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
        follow_up_mode: Option<goat2_contracts::FollowUpMode>,
    ) -> Result<(), Refusal> {
        let store = self.host.inner.store.clone();
        let card = store
            .card(&self.id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if card.engine.provider_instance_id == selection.instance_id {
            if runtime_mode.is_some() || follow_up_mode.is_some() {
                self.write_durable(vec![LogEvent::ThreadChanged(Box::new(
                    goat2_contracts::ThreadChanged {
                        runtime_mode,
                        follow_up_mode,
                        ..Default::default()
                    },
                ))])?;
            }
            return Ok(());
        }
        // The store refuses a move with something in flight (C5-24, lane A); a refused append
        // would fence the thread, so the same conditions are answered here first: what ending
        // the session cannot clear before it ends, its runless requests after.
        if let Some(fold) = store.fold(&self.id)
            && let Some(why) = switch_blocker(&fold, false)
        {
            return Err(Refusal::new(Reason::InvalidRequest, why));
        }
        if self.session.live.is_some() {
            // Ends the old instance's session; its runless requests close with it.
            self.stop_session("provider switched").await;
        }
        if let Some(fold) = store.fold(&self.id)
            && let Some(why) = switch_blocker(&fold, true)
        {
            return Err(Refusal::new(Reason::InvalidRequest, why));
        }
        let switched = goat2_contracts::ProviderSwitched {
            context_handoff_id: goat2_contracts::ContextHandoffId::new(new_id("handoff")),
            provider_instance_id: selection.instance_id.clone(),
            model_selection: selection,
            from_provider_instance_id: card.engine.provider_instance_id.clone(),
            from_model_selection: card.engine.model_selection.clone(),
            strategy: goat2_contracts::HandoffStrategy::FullThreadSummary,
        };
        let mut events = vec![LogEvent::ProviderSwitched(Box::new(switched))];
        if runtime_mode.is_some() || follow_up_mode.is_some() {
            events.push(LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode,
                    follow_up_mode,
                    ..Default::default()
                },
            )));
        }
        self.write_durable(events)?;
        Ok(())
    }

    pub(super) fn arm_idle(&mut self) {
        self.session.idle_gen += 1;
        let (gen_, tx, after) = (
            self.session.idle_gen,
            self.tx.clone(),
            self.host.inner.opts.idle_stop,
        );
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(Msg::IdleCheck(gen_));
        });
    }

    /// Decline one engine sign-in request while the session lives. The engine's error text can
    /// name the key, so only the reason is logged.
    /// A failed decline keeps the key for [Self::retry_undeclined_signin_keys].
    /// Callers remove their own entry first; a key that another open sign-in still holds (the
    /// session and a run can share one) is never declined.
    pub(super) async fn decline_signin_key(&mut self, key: &str, why: &str) {
        if self.session.signin_keys.iter().any(|(_, live)| live == key)
            || self.session.settled_signin_keys.contains(key)
        {
            return;
        }
        let Some(session) = &self.session.live else {
            return;
        };
        let answer = RequestAnswer {
            outcome: RequestOutcome::Decline,
            text: None,
            answers: None,
        };
        if session.session.answer_request(key, answer).await.is_err() {
            tracing::warn!(thread = %self.id, why, "failed to decline a sign-in; will retry");
            if !self.session.undeclined_signin_keys.iter().any(|k| k == key) {
                self.session.undeclined_signin_keys.push(key.to_owned());
            }
        } else {
            self.session.undeclined_signin_keys.retain(|k| k != key);
            self.session.settled_signin_keys.insert(key.to_owned());
        }
    }

    /// Retry the declines that failed earlier; a key that fails again stays for the next try.
    pub(super) async fn retry_undeclined_signin_keys(&mut self) {
        for key in std::mem::take(&mut self.session.undeclined_signin_keys) {
            // Never decline a key that belongs to an open sign-in again.
            if self
                .session
                .signin_keys
                .iter()
                .any(|(_, live)| live == &key)
            {
                continue;
            }
            self.decline_signin_key(&key, "retrying an earlier decline")
                .await;
        }
    }

    pub(super) fn drop_session(&mut self) {
        self.host.running_items_clear(&self.id);
        self.session.signin_keys.clear();
        self.session.undeclined_signin_keys.clear();
        self.session.settled_signin_keys.clear();
        self.session.turn_runs.clear();
        self.session.cut_items.clear();
        self.session.live_subagents.clear();
        let signins = std::mem::take(&mut self.session.session_signins);
        let mut closed = self.close_signins(&signins, "the engine stopped");
        let preserved = std::mem::take(&mut self.session.preserved_signins);
        closed.extend(self.close_signins(&preserved, "the engine stopped"));
        // Runless requests live only as long as the session that raised them.
        self.session.settled_session_keys.clear();
        let requests: Vec<RequestId> = self
            .session
            .session_requests
            .drain(..)
            .map(|(_, id)| id)
            .collect();
        closed.extend(self.close_signins(&requests, "the engine stopped"));
        if !closed.is_empty() {
            self.append(closed);
        }
        // A continuation the session held is gone with it: dropped, never sent as a prompt.
        let continuations: Vec<InputId> = self
            .queue
            .continuations
            .drain(..)
            .map(|(id, _)| id)
            .collect();
        self.cancel_queued(&continuations);
        if let Some(s) = self.session.live.take() {
            let mut sessions = self.host.inner.sessions.lock().expect("sessions");
            if sessions.get(&self.id).is_some_and(|(p, _)| *p == s.pgen) {
                sessions.remove(&self.id);
            }
            drop(sessions);
            self.host.engine_groups_changed();
            // What this session reported last, with nothing newer, now reads as stale.
            self.host.inner.providers.usage_session_ended(
                &self.host,
                &crate::providers::UsageProducer::new(self.id.clone(), s.pgen),
            );
        }
        self.host.revoke_tokens(&self.id);
    }

    /// PRD providers P9: the live session runs a program that changed since it started
    /// ([EngineSession::program_status] is Stale) and may stop now under the idle stop's
    /// conditions: no open runless request (the person may still answer it through this
    /// session) and no engine subagent still running or delivering. An open session-level
    /// sign-in keeps it for the same reason as a runless request: the person may still be
    /// finishing that login, and stopping would decline it. A queued engine continuation also
    /// keeps the session: only this session can run it, and stopping would drop it. Callers
    /// check the phase; a running turn is never stopped for this.
    pub(super) fn stale_session_restartable(&mut self) -> bool {
        let Some(s) = &self.session.live else {
            return false;
        };
        if s.session.program_status() != ProgramStatus::Stale {
            return false;
        }
        self.prune_ended_subagents();
        self.session.session_requests.is_empty()
            && !self
                .session
                .session_signins
                .iter()
                .any(|id| self.is_open(id))
            && !self
                .session
                .preserved_signins
                .iter()
                .any(|id| self.is_open(id))
            && self.session.live_subagents.is_empty()
            && self.queue.continuations.is_empty()
    }

    pub(super) async fn stop_session(&mut self, why: &str) {
        // Last chance for declines that failed earlier; the session ends after this.
        self.retry_undeclined_signin_keys().await;
        if let Some(s) = &self.session.live {
            let mut declined: Vec<&String> = Vec::new();
            for (id, key) in &self.session.signin_keys {
                // Each key is declined once; the engine's error text can name it, so it is not
                // logged.
                if declined.contains(&key) || self.session.settled_signin_keys.contains(key) {
                    continue;
                }
                declined.push(key);
                if self.is_open(id)
                    && s.session
                        .answer_request(
                            key,
                            RequestAnswer {
                                outcome: RequestOutcome::Decline,
                                text: None,
                                answers: None,
                            },
                        )
                        .await
                        .is_err()
                {
                    tracing::warn!(thread = %self.id, "failed to decline a sign-in before stopping the engine");
                }
            }
            tracing::info!(thread = %self.id, why, "stopping engine process");
            s.session.shutdown().await;
        }
        self.drop_session();
        // Events from the stopped process are ignored from here on.
        self.session.pgen += 1;
    }
}
