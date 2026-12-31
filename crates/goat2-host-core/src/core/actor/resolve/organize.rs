//! Actor methods: Thread organization, detaching from parents/launchers, and queue edits.

use super::err_refusal;
use super::*;
use crate::core::queue_policy;
use crate::thread_actions::{self, OrganizeOp, detach};

pub(in crate::core::actor) fn runtime_mode_ceiling_refusal(
    thread_id: &ThreadId,
    actual: &goat2_contracts::RuntimeMode,
    ceiling: Option<&goat2_contracts::RuntimeMode>,
) -> Refusal {
    Refusal::new(
        Reason::RuntimeModeEscalationDenied,
        format!(
            "Thread {} runs in {} mode, above caller ceiling {}.",
            thread_id,
            actual.as_str(),
            ceiling.map_or("unknown", |c| c.as_str())
        ),
    )
}

pub(in crate::core::actor) fn check_runtime_mode_ceiling(
    thread_id: &ThreadId,
    actual: &goat2_contracts::RuntimeMode,
    ceiling: &goat2_contracts::RuntimeMode,
) -> Result<(), Refusal> {
    if crate::bot::routing::exceeds(ceiling, actual) {
        return Err(runtime_mode_ceiling_refusal(
            thread_id,
            actual,
            Some(ceiling),
        ));
    }
    Ok(())
}

fn input_changed(input_id: InputId) -> InputChanged {
    InputChanged {
        input_id,
        text: None,
        mode: None,
        cancelled: None,
        position: None,
        starts_run: None,
    }
}

fn find_queued<'a>(pending: &'a [QueuedInput], id: &InputId) -> Result<&'a QueuedInput, Refusal> {
    pending
        .iter()
        .find(|q| &q.input_id == id)
        .ok_or_else(|| Refusal::new(Reason::NotQueued, "the input is no longer queued"))
}

impl Actor {
    /// A thread action, decided once on the card and fold read under the thread's write lock
    /// (writers outside this actor, such as a pin, an archive, an agent's request.ask or the
    /// auto-settle sweep, either land before that read and are seen, or after the commit). One
    /// append carries everything it does: withdrawn questions (`request.resolved` cancel),
    /// dropped automatic inputs (`input.changed` cancelled) and its `thread.changed`. Telling the
    /// engine about a withdrawn question comes after the commit; a failure there is logged and
    /// changes nothing in the log (the question is closed either way, and settling leaves the
    /// session to its idle stop).
    #[inline(never)]
    pub(in crate::core::actor) fn organize(
        &mut self,
        op: OrganizeOp,
    ) -> BoxFuture<'_, Result<goat2_contracts::ThreadCard, Refusal>> {
        self.organize_with_ceiling(op, None)
    }

    #[inline(never)]
    pub(in crate::core::actor) fn organize_with_ceiling(
        &mut self,
        op: OrganizeOp,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> BoxFuture<'_, Result<goat2_contracts::ThreadCard, Refusal>> {
        Box::pin(self.organize_with_ceiling_inner(op, runtime_mode_ceiling))
    }

    pub(in crate::core::actor) async fn organize_with_ceiling_inner(
        &mut self,
        op: OrganizeOp,
        runtime_mode_ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> Result<goat2_contracts::ThreadCard, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        let store = self.host.inner.store.clone();
        let id = self.id.clone();
        let running = !matches!(self.phase, Phase::Idle);
        let automatic: Vec<InputId> = self.continuations.iter().map(|(i, _)| i.clone()).collect();
        let engine_requests: Vec<RequestId> = self
            .session_requests
            .iter()
            .map(|(_, r)| r.clone())
            .collect();
        // Only a settle that names the run it expects needs the latest run (a log read on an
        // idle thread, never in a sweep).
        let latest_run_id = match &op {
            OrganizeOp::Settle {
                expected_latest_run_id: Some(_),
                ..
            } => self.latest_run_id()?,
            _ => None,
        };
        let mut outcome: Option<Result<thread_actions::Plan, Refusal>> = None;
        let written = self.host.append_decided(&self.id, |card| {
            if let Some(ref ceiling) = runtime_mode_ceiling
                && let Err(refusal) =
                    check_runtime_mode_ceiling(&self.id, &card.engine.runtime_mode, ceiling)
            {
                outcome = Some(Err(refusal));
                return Vec::new();
            }
            let Some(fold) = store.fold(&id) else {
                outcome = Some(err_refusal(Reason::ThreadNotFound, "thread not found"));
                return Vec::new();
            };
            let pending: Vec<QueuedInput> = fold
                .queued_inputs
                .iter()
                .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
                .cloned()
                .collect();
            let facts = thread_actions::ActorFacts {
                running,
                pending,
                automatic: automatic.clone(),
                latest_run_id: latest_run_id.clone(),
                engine_requests: engine_requests.clone(),
            };
            match thread_actions::decide(&op, card, &fold, &facts, thread_actions::now_ms()) {
                Err(refusal) => {
                    outcome = Some(Err(refusal));
                    Vec::new()
                }
                Ok(plan) => {
                    let mut events: Vec<LogEvent> = plan
                        .cancel_requests
                        .iter()
                        .map(|request_id| {
                            let is_usage_limit = fold.open_requests.iter().any(|r| {
                                &r.request_id == request_id && r.kind == RequestKind::UsageLimit
                            });
                            super::super::finish::resolved_request_event(
                                request_id.clone(),
                                if is_usage_limit {
                                    RequestOutcome::Withdrawn
                                } else {
                                    RequestOutcome::Cancel
                                },
                                None,
                            )
                        })
                        .collect();
                    events.extend(plan.cancel_inputs.iter().map(|input_id| {
                        LogEvent::InputChanged(InputChanged {
                            cancelled: Some(true),
                            ..input_changed(input_id.clone())
                        })
                    }));
                    if let Some(change) = &plan.change {
                        events.push(LogEvent::ThreadChanged(Box::new(change.clone())));
                    }
                    outcome = Some(Ok(plan));
                    events
                }
            }
        });
        let appended = written.map_err(|err| self.write_failed(&err, OnRefused::Refuse))?;
        let plan = match outcome {
            Some(res) => res?,
            None => return err_refusal(Reason::ThreadNotFound, "thread not found"),
        };
        // After the commit, dropped continuations are forgotten. Withdrawn questions are only
        // the agent's own (MCP request.ask): a request the engine has open refuses the settle,
        // so the engine is never told about a withdrawal.
        self.continuations
            .retain(|(input, _)| !plan.cancel_inputs.contains(input));
        // Any explicit user organization affecting snooze/settlement revokes actor-owned snooze
        // provenance so manual snoozes are never cleared as usage-limit snoozes.
        if matches!(
            op,
            OrganizeOp::Snooze { .. } | OrganizeOp::Unsnooze | OrganizeOp::Settle { .. }
        ) {
            self.usage_limit_snooze = None;
            if matches!(op, OrganizeOp::Settle { .. }) {
                self.usage_limit_snooze_attempted_until = None;
            }
        }
        // v1 detaches the provider sessions on `thread.settle` (Orchestrator.ts:2884-2888;
        // owner parity decision 2026-11-29): the engine stops now, not at the idle timeout. A
        // settle is admitted only on an idle thread with no engine request open.
        if matches!(op, OrganizeOp::Settle { .. }) {
            if matches!(self.phase, Phase::Idle) && self.session.is_some() {
                self.stop_session("settled").await;
            }
            if appended.is_some() {
                crate::projects::scripts::on_thread_settled(&self.host, self.id.clone());
            }
        }
        match appended {
            Some(appended) => Ok(appended.card),
            None => self
                .card()
                .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found")),
        }
    }

    /// Cuts this thread off its parent or launcher ([detach::decide], [Host::detach_thread]).
    pub(in crate::core::actor) async fn detach(
        &mut self,
        ceiling: Option<goat2_contracts::RuntimeMode>,
    ) -> Result<ThreadCard, Refusal> {
        if self.is_fenced() {
            return Err(fenced_refusal());
        }
        if let Some(refused) = brain_refusal() {
            return Err(refused);
        }
        let missing = || Refusal::new(Reason::ThreadNotFound, "thread not found");
        let store = self.host.inner.store.clone();
        let card = store.card(&self.id).ok_or_else(missing)?;
        let running = !matches!(self.phase, Phase::Idle)
            || self.preparing
            || self.host.is_thread_running(&self.id);
        detach::decide(&card, running, ceiling.as_ref())?;
        let owner = detach::link_owner(&card).ok_or_else(missing)?;
        if crate::bot::capabilities::passes_limits_on(&self.host, &owner) {
            return Err(thread_actions::refuse(detach::CARRIES_LIMITS.into()));
        }
        // Private connector content is followed over the link: keep the mark on both ends. So is who started it all.
        self.host.carry_private_output(&owner, &self.id);
        let origin_client = detach::outside_origin(&self.id, |id| store.card(id));
        let seq = store.last_seq(&owner).unwrap_or(0);
        let dispatch = self.host.inner.mesh.remote_dispatch();
        let card = dispatch.cut_local_launch(&self.id, seq, || {
            let mut refused = missing();
            let written = self.host.append_decided(&self.id, |card| {
                match detach::decide(card, running, ceiling.as_ref()) {
                    Ok(change) => {
                        let origin_client = origin_client.clone();
                        let change = goat2_contracts::ThreadChanged {
                            origin_client,
                            ..change
                        };
                        return vec![LogEvent::ThreadChanged(Box::new(change))];
                    }
                    Err(refusal) => refused = refusal,
                }
                Vec::new()
            });
            match written {
                Ok(appended) => appended.map(|a| a.card).ok_or(refused),
                Err(err) => Err(self.write_failed(&err, OnRefused::Refuse)),
            }
        })?;
        self.parent = None;
        self.host.runtime_update(&self.id, |rt| {
            rt.parent = None;
            rt.kind = Some(card.kind.clone());
        });
        self.host.detach_child_waiters(&self.id);
        // An idle worker's engine session was briefed as a child: the next turn starts afresh.
        if matches!(self.phase, Phase::Idle) && self.session.is_some() {
            self.stop_session("detached").await;
        }
        Ok(card)
    }

    /// The thread's latest run: the active one, else the last `run.started` in the log (read
    /// backwards a page at a time; only for a settle that names its expected run).
    /// A failed read is an internal refusal, never a `stale_run` the run did not earn.
    pub(in crate::core::actor) fn latest_run_id(&self) -> Result<Option<RunId>, Refusal> {
        if let Phase::Running(run) = &self.phase {
            return Ok(Some(run.run_id.clone()));
        }
        self.host
            .inner
            .store
            .latest_run_started(&self.id)
            .map_err(|err| {
                tracing::warn!(thread = %self.id, %err, "could not read the latest run");
                Refusal::new(Reason::Internal, "could not read the thread's latest run")
            })
    }

    #[inline(never)]
    pub(in crate::core::actor) fn edit_queue(
        &mut self,
        edit: QueueEdit,
    ) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.edit_queue_inner(edit))
    }

    pub(in crate::core::actor) fn check_queue_cas(
        &self,
        expected: Option<u64>,
    ) -> Result<(), Refusal> {
        let current = self.host.queue_revision(&self.id);
        goat2_host_ports::core::queue_revision::check_queue_revision_cas(current, expected).map_err(
            |err| Refusal {
                code: Reason::QueueRevisionMismatch,
                message: err.message,
                passing: false,
                details: err.details,
            },
        )
    }

    pub(in crate::core::actor) async fn edit_queue_inner(
        &mut self,
        edit: QueueEdit,
    ) -> Result<(), Refusal> {
        let expected_rev = match &edit {
            QueueEdit::Edit {
                expected_queue_revision: r,
                ..
            }
            | QueueEdit::Cancel {
                expected_queue_revision: r,
                ..
            }
            | QueueEdit::Reorder {
                expected_queue_revision: r,
                ..
            } => *r,
            QueueEdit::PromoteToSteer { .. } => None,
        };
        self.check_queue_cas(expected_rev)?;
        let pending = self.pending();
        let is_queued = |id: &InputId| pending.iter().any(|q| &q.input_id == id);
        // An engine continuation resumes the turn the engine holds: its text is never a prompt
        // (no steer) and is the engine's own (no edit). Cancel and reorder apply as usual.
        let continuation = |id: &InputId| self.continuations.iter().any(|(c, _)| c == id);
        let events = match edit {
            QueueEdit::Edit {
                input_id,
                text,
                is_outside,
                ..
            } => {
                let q = find_queued(&pending, &input_id)?;
                queue_policy::editable(q, Some(&text))?;
                if continuation(&input_id) {
                    return err_refusal(
                        Reason::NotAllowed,
                        "an engine continuation cannot be edited",
                    );
                }
                // The message keeps the name of whoever sent it. Its new words are the owner's once they are written.
                let words = crate::cua::desk_log::edit_words(&input_id);
                let (host, thread) = (self.host.clone(), self.id.clone());
                let note = |are_theirs| {
                    let screen = host.screen_state();
                    screen.note_owner_words(&thread, words.clone(), are_theirs);
                };
                note(false);
                let events = vec![LogEvent::InputChanged(InputChanged {
                    text: Some(text),
                    ..input_changed(input_id)
                })];
                self.write_command_async(events).await?;
                note(!is_outside);
                return Ok(());
            }
            QueueEdit::Cancel { input_id, .. } => {
                let q = find_queued(&pending, &input_id)?;
                queue_policy::editable(q, None)?;
                let events = vec![LogEvent::InputChanged(InputChanged {
                    cancelled: Some(true),
                    ..input_changed(input_id.clone())
                })];
                self.write_command_async(events).await?;
                // A cancelled continuation is gone: its key is never started.
                self.continuations.retain(|(id, _)| *id != input_id);
                // Discarding the last held queued input clears the Stop hold so future wakes
                // are not silently stuck behind an empty queue.
                if self.held && self.pending().is_empty() {
                    self.set_held(false);
                }
                return Ok(());
            }
            QueueEdit::Reorder { input_ids, .. } => {
                if input_ids.iter().any(|id| !is_queued(id)) {
                    return err_refusal(Reason::NotQueued, "the input is no longer queued");
                }
                let fold = self.fold().unwrap_or_default();
                // Positions are indexes in the whole queue (including the active run's inputs).
                let offset = fold.queued_inputs.len() - pending.len();
                // A screen lists only waiting inputs: inputs starting the next run keep their
                // place at the front unless the reorder names them.
                let starting: Vec<InputId> = pending
                    .iter()
                    .map(|q| q.input_id.clone())
                    .filter(|id| fold.starting_input_ids.contains(id) && !input_ids.contains(id))
                    .collect();
                let moved: Vec<_> = starting.into_iter().chain(input_ids).collect();
                queue_policy::reorder(&pending, &moved)?;
                moved
                    .into_iter()
                    .enumerate()
                    .map(|(i, id)| {
                        LogEvent::InputChanged(InputChanged {
                            position: Some((offset + i) as u32),
                            ..input_changed(id)
                        })
                    })
                    .collect()
            }
            QueueEdit::PromoteToSteer { input_id } => {
                let run = match &self.phase {
                    Phase::Running(run) => Some(run),
                    _ => None,
                };
                let steerable = self.session.is_some()
                    && self
                        .card()
                        .is_some_and(|card| self.engine_steers_now(&card));
                let q = pending.iter().find(|q| q.input_id == input_id);
                if q.is_some_and(|q| q.model_override.is_some()) {
                    return err_refusal(
                        Reason::InvalidRequest,
                        "This message runs on its own model for one reply, so it cannot be steered into the running turn.",
                    );
                }
                queue_policy::promote(
                    q,
                    queue_policy::PromoteState {
                        continuation: continuation(&input_id),
                        running: run.is_some(),
                        stopping: run.is_some_and(|run| run.stopping),
                        resend_blocked: self.resend_blocked(),
                        steerable,
                        turn_ready: run.is_some_and(|run| !run.turn_id.is_empty()),
                    },
                )?;
                // InputSteering persists the send boundary. A decline restores the original
                // input and mode, while an accepted steer is removed by InputDelivered.
                self.steer_now(q.expect("promote checked queued input"), false)
                    .await?;
                return Ok(());
            }
        };
        self.write_command_async(events).await?;
        Ok(())
    }
}
