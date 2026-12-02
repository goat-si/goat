use super::Actor;
use super::msg::{Msg, Refusal};
use super::phase::ActorPhase;
use crate::api::Reason;

impl Actor {
    /// Whether the workspace keeps the queue from starting: it is being prepared (a task is
    /// started when none runs) or its preparation failed and waits for Retry.
    pub(super) fn preparation_blocks(&mut self) -> bool {
        let Some(workspace) = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
        else {
            return false;
        };
        match workspace.preparation {
            Some(goat2_contracts::WorktreePreparation::Preparing) => {
                if !matches!(self.phase, ActorPhase::Preparing) {
                    self.start_preparation(&workspace);
                }
                true
            }
            Some(goat2_contracts::WorktreePreparation::Failed) => true,
            _ => false,
        }
    }

    pub(super) fn on_prepared(
        &mut self,
        result: Result<
            crate::worktree::prepare::Prepared,
            crate::worktree::prepare::PreparationFailure,
        >,
    ) {
        self.host
            .inner
            .preparations
            .lock()
            .unwrap()
            .remove(&self.id);
        if matches!(self.phase, ActorPhase::Preparing) {
            self.phase = ActorPhase::Idle;
        }
        if self.is_fenced() || self.phase.is_deleted() {
            return;
        }
        let ready = result.is_ok();
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        let events = crate::worktree::wiring::prepared_events(&self.id, card.workspace, result);
        // The saved launch goes only once the ready workspace is in the log.
        if self.append(events).is_some() && ready {
            crate::worktree::wiring::forget_launch(&self.host.inner.opts.data_dir, &self.id);
        }
        self.maybe_start();
    }

    /// Starts the preparation task. Admission and registration happen under the registry lock
    /// that shutdown drains after it set `shutting_down`, so a task either is refused here or is
    /// in the registry shutdown aborts and awaits.
    pub(super) fn start_preparation(&mut self, workspace: &goat2_contracts::ThreadWorkspace) {
        let data_dir = self.host.inner.opts.data_dir.clone();
        let saved = crate::worktree::wiring::load_launch(&data_dir, &self.id);
        let strategy = self
            .host
            .inner
            .workspace_strategies
            .lock()
            .unwrap()
            .get(&self.id)
            .cloned();
        let extras = self
            .host
            .inner
            .workspace_extras
            .lock()
            .unwrap()
            .get(&self.id)
            .cloned();
        let request = match &saved {
            Err(detail) => Err(crate::worktree::prepare::PreparationFailure {
                error: format!("This thread's saved worktree launch cannot be read: {detail}"),
                can_retry: true,
                reason: goat2_contracts::PreparationFailureReason::InvalidInput,
                log: None,
                created: None,
            }),
            Ok(None) if self.host.inner.store.card(&self.id).is_some_and(|card| card.forked_from.is_some()) => {
                Err(crate::worktree::prepare::PreparationFailure {
                    error: "This fork's saved worktree launch is missing; its uncommitted changes cannot be recovered.".into(),
                    can_retry: false,
                    reason: goat2_contracts::PreparationFailureReason::InvalidInput,
                    log: None,
                    created: None,
                })
            }
            Ok(saved) => {
                let saved_ref = saved.as_ref();
                let request = crate::worktree::wiring::request(
                    &self.host.inner.opts,
                    workspace,
                    strategy.or_else(|| saved_ref.map(|s| s.strategy.clone())),
                    saved_ref
                        .map(|s| s.extras.clone())
                        .or(extras)
                        .unwrap_or_default(),
                    saved_ref,
                );
                // A thread without a saved launch (started before launches were saved) gets one
                // now, so this attempt can record its branch and checkout like any other.
                match request {
                    Ok(req) if saved.is_none() => crate::worktree::wiring::save_launch(
                        &data_dir,
                        &self.id,
                        &crate::worktree::wiring::StoredLaunch {
                            strategy: req.strategy.clone(),
                            extras: req.extras.clone(),
                            planned_branch: None,
                            created: None,
                            fork_admission: None,
                        },
                    )
                    .map(|()| req)
                    .map_err(|e| {
                        crate::worktree::prepare::PreparationFailure {
                            error: format!("Could not save this thread's worktree launch: {e}"),
                            can_retry: true,
                            reason: goat2_contracts::PreparationFailureReason::Add,
                            log: None,
                            created: None,
                        }
                    }),
                    other => other,
                }
            }
        };
        let mut registry = self.host.inner.preparations.lock().unwrap();
        if self.host.is_shutting_down() {
            return;
        }
        self.phase = ActorPhase::Preparing;
        let activity = self.host.inner.sched.preparation_activity();
        let tx = self.tx.clone();
        let id = self.id.clone();
        let task = tokio::spawn(async move {
            let _activity = activity;
            let result = match request {
                Ok(request) => {
                    let created_tx = tx.clone();
                    let on_progress = move |progress: crate::worktree::prepare::PrepareProgress| {
                        crate::worktree::wiring::record_progress(&data_dir, &id, &progress)?;
                        if let crate::worktree::prepare::PrepareProgress::Created(created) =
                            progress
                        {
                            let _ = created_tx.send(Msg::PreparationCreated(created));
                        }
                        Ok(())
                    };
                    crate::worktree::prepare::prepare_with(
                        &crate::worktree::git::Git::default(),
                        &request,
                        &on_progress,
                    )
                    .await
                }
                Err(failure) => Err(failure),
            };
            let _ = tx.send(Msg::Prepared(result));
        });
        registry.insert(self.id.clone(), task);
    }

    /// Keeps a worktree the running preparation made on the card (still `preparing`), so a
    /// setup failure, a host stop or a Retry finds it instead of making another.
    pub(super) fn on_preparation_created(
        &mut self,
        created: &crate::worktree::prepare::CreatedCheckout,
    ) {
        let Some(workspace) = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .filter(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Preparing))
        else {
            return;
        };
        self.append(vec![crate::worktree::wiring::workspace_changed(
            crate::worktree::wiring::with_created(workspace, created),
        )]);
    }

    /// v1 `thread.retry` (`entries/thread.ts:391`): only a failed workspace preparation is
    /// retried, without a new message; the queued inputs it held run once it is ready.
    pub(super) fn retry_preparation(&mut self) -> Result<(), Refusal> {
        let workspace = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .filter(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
            .ok_or_else(|| {
                Refusal::new(
                    Reason::NotAllowed,
                    "Only a failed workspace preparation can be retried; send a new message instead.",
                )
            })?;
        let mut workspace = workspace;
        workspace.preparation = Some(goat2_contracts::WorktreePreparation::Preparing);
        // After a restart the launch comes from its saved file (every option as asked), else
        // from the card. One guard: the map is never locked twice.
        let known = self
            .host
            .inner
            .workspace_strategies
            .lock()
            .unwrap()
            .contains_key(&self.id);
        if !known {
            // The saved launch has every option as asked; the card stands in for a thread
            // started before launches were saved. An unreadable launch is reported when the
            // preparation starts.
            let saved =
                crate::worktree::wiring::load_launch(&self.host.inner.opts.data_dir, &self.id)
                    .ok()
                    .flatten();
            let (strategy, extras) = match saved {
                Some(launch) => (Some(launch.strategy), launch.extras),
                None => (
                    crate::worktree::prepare::strategy_of(&workspace),
                    Default::default(),
                ),
            };
            if extras != crate::worktree::prepare::PrepareExtras::default() {
                self.host
                    .inner
                    .workspace_extras
                    .lock()
                    .unwrap()
                    .insert(self.id.clone(), extras);
            }
            if let Some(strategy) = strategy {
                self.host
                    .inner
                    .workspace_strategies
                    .lock()
                    .unwrap()
                    .insert(self.id.clone(), strategy);
            }
        }
        self.append(vec![crate::worktree::wiring::workspace_changed(workspace)]);
        self.maybe_start();
        Ok(())
    }

    /// A card left `preparing` by a host stop shows as a failed preparation with Retry (PRD
    /// part5/worktree §3: nothing was sent, so it is "not sent yet", never "maybe sent").
    pub(super) fn settle_interrupted_preparation(&mut self) {
        let Some(workspace) = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
        else {
            return;
        };
        if workspace.preparation != Some(goat2_contracts::WorktreePreparation::Preparing)
            || self
                .host
                .inner
                .workspace_strategies
                .lock()
                .unwrap()
                .contains_key(&self.id)
        {
            return;
        }
        let events = crate::worktree::wiring::prepared_events(
            &self.id,
            Some(workspace),
            Err(crate::worktree::prepare::PreparationFailure {
                error:
                    "GOAT stopped while it was preparing this worktree. Retry prepares it again."
                        .into(),
                can_retry: true,
                reason: goat2_contracts::PreparationFailureReason::Add,
                log: None,
                created: None,
            }),
        );
        self.append(events);
    }
}
