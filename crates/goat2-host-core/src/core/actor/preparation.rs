//! Actor methods: Workspace preparation: start, retry, failure and settle.

use super::*;

impl Actor {
    /// Asks the running preparation to stop (cooperative; it settles through `Msg::Prepared`).
    pub(super) fn cancel_preparation(&self) {
        if let Some(cancel) = &self.preparation_cancel {
            cancel.send_replace(true);
        }
    }

    /// Whether this thread's workspace preparation failed and waits for Retry.
    pub(super) fn preparation_failed(&self) -> bool {
        self.host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .is_some_and(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
    }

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
                if !self.preparing {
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
        // A successful preparation stays ready even after a late Stop: an async setup may
        // already run, and a Retry could launch a second copy. The Stop's hold keeps the input.
        self.preparation_cancel = None;
        self.preparing = false;
        self.host
            .inner
            .forge
            .lock_preparations()
            .unwrap()
            .remove(&self.id);
        let ready = result.is_ok();
        let Some(card) = self.host.inner.store.card(&self.id) else {
            return;
        };
        let events = crate::worktree::wiring::prepared_events(&self.id, card.workspace, result);
        // A delegated child's failed preparation ends no run: its parent hears it here (P1-01.7).
        let parent_notice =
            crate::core::child_preparation::notice(&self.id, self.parent.as_ref(), &events);
        // The saved launch goes only once the ready workspace is in the log.
        if self.append(events).is_some() {
            if ready {
                crate::worktree::wiring::forget_launch(&self.host.inner.opts.data_dir, &self.id);
            }
            if let Some(notice) = parent_notice {
                crate::core::child_preparation::send(notice, &self.host);
            }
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
            .forge
            .lock_workspace_strategies()
            .unwrap()
            .get(&self.id)
            .cloned();
        let extras = {
            let mut extras = self.host.inner.forge.lock_workspace_extras().unwrap();
            let current = extras.get(&self.id).cloned();
            if let Some(entry) = extras.get_mut(&self.id) {
                entry.skip_setup = false;
            }
            current
        };
        let request = match &saved {
            Err(detail) => Err(crate::worktree::prepare::PreparationFailure {
                error: format!("This thread's saved worktree launch cannot be read: {detail}"),
                can_retry: true,
                reason: goat2_contracts::PreparationFailureReason::InvalidInput,
                log: None,
                created: None,
                setup_script_approval: None,
            }),
            Ok(None) if self.host.inner.store.card(&self.id).is_some_and(|card| card.forked_from.is_some()) => {
                Err(crate::worktree::prepare::PreparationFailure {
                    error: "This fork's saved worktree launch is missing; its uncommitted changes cannot be recovered.".into(),
                    can_retry: false,
                    reason: goat2_contracts::PreparationFailureReason::InvalidInput,
                    log: None,
                    created: None,
                    setup_script_approval: None,
                })
            }
            Ok(saved) => {
                let saved_ref = saved.as_ref();
                let request = crate::worktree::wiring::request(
                    &self.host.inner.opts,
                    workspace,
                    strategy.or_else(|| saved_ref.map(|s| s.strategy.clone())),
                    extras
                        .or_else(|| saved_ref.map(|s| s.extras.clone()))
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
                            setup_script_approval: None,
                        }
                    }),
                    other => other,
                }
            }
        };
        let mut registry = self.host.inner.forge.lock_preparations().unwrap();
        if self.host.is_shutting_down() {
            return;
        }
        self.preparing = true;
        self.preparation_gen += 1;
        let generation = self.preparation_gen;
        let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
        self.preparation_cancel = Some(cancel);
        let activity = self.host.inner.sched.preparation_activity();
        let tx = self.tx.clone();
        let id = self.id.clone();
        let prep_host = self.host.clone();
        let project_id = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.project_id);
        let task = tokio::spawn(async move {
            let _activity = activity;
            let done = tx.clone();
            let work = async move {
                #[cfg(test)]
                if PANIC_PREPARATION.lock().unwrap().remove(&id) {
                    panic!("injected preparation panic");
                }
                match request {
                    Ok(request) => {
                        let managed_root =
                            goat2_host_ports::mcp::remote_dispatch::managed_or_fallback_root(
                                &data_dir,
                                &request.strategy,
                                &request.project_root,
                            );
                        if let Some(pid) = project_id.as_ref()
                            && matches!(
                                request.strategy,
                                goat2_contracts::WorkspaceStrategy::Worktree {
                                    start_from_origin: Some(false),
                                    ..
                                }
                            )
                        {
                            let _ = crate::projects::auto_pull::run_auto_pull_for_project_id(
                                &prep_host, pid,
                            )
                            .await;
                        }
                        let created_tx = tx.clone();
                        let on_progress =
                            move |progress: crate::worktree::prepare::PrepareProgress| {
                                crate::worktree::wiring::record_progress(
                                    &data_dir, &id, &progress,
                                )?;
                                if let crate::worktree::prepare::PrepareProgress::Created(created) =
                                    progress
                                {
                                    if let Err(error) = crate::worktree::managed_record::insert(
                                        &data_dir,
                                        std::path::Path::new(&created.path),
                                        &managed_root,
                                        id.as_str(),
                                    ) {
                                        tracing::warn!(%error, "could not record managed worktree ownership");
                                    }
                                    let _ = created_tx
                                        .send(Msg::PreparationCreated(generation, created));
                                }
                                Ok(())
                            };
                        crate::worktree::prepare::prepare_cancellable(
                            &crate::worktree::git::Git::default(),
                            &request,
                            &on_progress,
                            cancel_rx,
                        )
                        .await
                    }
                    Err(failure) => Err(failure),
                }
            };
            // P0-03.3 (v1 #3595): a preparation that panics still settles, as a failed
            // preparation with Retry, instead of leaving the card `preparing` with nothing behind
            // it. Caught in this task, so a shutdown abort still drops it (and its children).
            let result = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(work))
                .await
                .unwrap_or_else(|_| {
                    Err(crate::worktree::prepare::PreparationFailure {
                        error:
                            "Preparing this worktree stopped unexpectedly. Retry prepares it again."
                                .into(),
                        can_retry: true,
                        reason: goat2_contracts::PreparationFailureReason::Add,
                        log: None,
                        created: None,
                        setup_script_approval: None,
                    })
                });
            let _ = done.send(Msg::Prepared(generation, result));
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
    /// The run the card shows as given up on ([ProviderWaitState::Exhausted]), while no run goes.
    pub(super) fn exhausted_run(&self) -> Option<RunId> {
        if !matches!(self.phase, Phase::Idle) {
            return None;
        }
        self.host
            .runtime_of(&self.id)
            .and_then(|rt| rt.provider_wait)
            .filter(|w| w.state == goat2_contracts::ProviderWaitState::Exhausted)
            .map(|w| w.run_id)
    }

    /// retry_thread on a run the host gave up on (its provider did not recover): that run's
    /// messages are sent again as the person's follow-ups, keyed by run and input so a repeated
    /// Retry sends them once.
    #[inline(never)]
    pub(super) fn retry_stalled_run(
        &mut self,
        run_id: RunId,
    ) -> BoxFuture<'_, Result<(), Refusal>> {
        Box::pin(self.retry_stalled_run_inner(run_id))
    }

    pub(super) async fn retry_stalled_run_inner(&mut self, run_id: RunId) -> Result<(), Refusal> {
        let lines = self
            .host
            .store()
            .read_after(&self.id, 0)
            .map_err(|_| Refusal::new(Reason::Internal, "could not read the thread's log"))?;
        let input_ids: Vec<InputId> = lines
            .iter()
            .find_map(|line| match &line.event {
                LogEvent::RunStarted(started) if started.run_id == run_id => {
                    Some(started.input_ids.clone())
                }
                _ => None,
            })
            .unwrap_or_default();
        if input_ids
            .iter()
            .any(goat2_host_ports::core::persistence::is_resume)
        {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "A paused continuation cannot be retried as a new message. Send a new request.",
            ));
        }
        // Each input once per stalled run: one an earlier Retry already sent (all of them, or the
        // first ones before a refusal) is not sent again.
        let key = |input: &InputId| format!("retry:{run_id}:{input}");
        let resent: std::collections::HashSet<&str> = lines
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::InputAccepted(accepted) => Some(accepted.client_request_id.as_str()),
                _ => None,
            })
            .collect();
        let inputs: Vec<InputAccepted> = input_ids
            .iter()
            .filter_map(|id| {
                lines.iter().find_map(|line| match &line.event {
                    LogEvent::InputAccepted(accepted) if &accepted.input_id == id => {
                        Some(accepted.clone())
                    }
                    _ => None,
                })
            })
            .collect();
        if inputs.is_empty() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "The stopped run has no message to send again; send a new message instead.",
            ));
        }
        let pending: Vec<InputAccepted> = inputs
            .into_iter()
            .filter(|accepted| !resent.contains(key(&accepted.input_id).as_str()))
            .collect();
        for accepted in pending {
            let client_request_id = key(&accepted.input_id);
            // Sent again as it was sent first: a person's message as theirs, an agent's as the
            // agent's. A child's result is not a child's report any more: a system input.
            let from = match accepted.from {
                InputSource::Child { .. } => InputSource::System,
                from => from,
            };
            self.accept_with(
                NewInput {
                    caller_run: None,
                    from,
                    created_by: accepted.created_by,
                    sender_thread_id: accepted.sender_thread_id,
                    creation_source: accepted.creation_source,
                    text: accepted.text,
                    attachments: accepted.attachments,
                    context_records: accepted.context_records,
                    mode: Some(InputMode::Followup),
                    client_request_id,
                    kind: None,
                    source: None,
                    request_hash: None,
                    target_boundary: None,
                    // Its one-reply model goes with it; the send checks it again.
                    model_override: accepted.model_override,
                    quoted_message: accepted.quoted_message,
                    trigger: None,
                },
                Vec::new(),
                false,
            )
            .await?;
        }
        self.publish_wait(None);
        Ok(())
    }

    /// The refusal a person saw: the latest `workspace_preparation` item, when it is
    /// `expected_run_id`'s and the workspace has not changed since (exactly one workspace change
    /// after it, the one that marked it failed, equal to `workspace`). Returns its reason and
    /// approval details; `None` when the latest refusal is another run's or the workspace moved on.
    pub(super) fn observed_preparation_refusal(
        &self,
        workspace: &goat2_contracts::ThreadWorkspace,
        expected_run_id: &RunId,
    ) -> Result<Option<ObservedRefusal>, Refusal> {
        let before = self
            .host
            .inner
            .store
            .last_seq(&self.id)
            .unwrap_or(0)
            .saturating_add(1);
        let (lines, _) = self
            .host
            .inner
            .store
            .read_page(&self.id, before, 64)
            .map_err(|_| {
                Refusal::new(
                    Reason::NotAllowed,
                    "Could not verify the setup refusal for this retry.",
                )
            })?;
        let latest = lines
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, line)| match &line.event {
                LogEvent::ItemCompleted(done) => match &done.item.body {
                    TurnItemBody::WorkspacePreparation {
                        reason,
                        setup_script_approval,
                        ..
                    } => Some((index, reason, setup_script_approval, &done.run_id)),
                    _ => None,
                },
                _ => None,
            });
        let Some((index, reason, approval, run_id)) = latest else {
            return Ok(None);
        };
        let mut changes = lines[index + 1..]
            .iter()
            .filter_map(|line| match &line.event {
                LogEvent::ThreadChanged(change) => change.workspace.as_ref(),
                _ => None,
            });
        let unchanged =
            changes.next() == Some(&Some(workspace.clone())) && changes.next().is_none();
        if run_id != expected_run_id || !unchanged {
            return Ok(None);
        }
        Ok(Some((reason.clone(), approval.clone())))
    }

    /// `approve_worktree_script` (person-only WS frame): record the approval of the setup script
    /// or `post-checkout` hook the refusal `expected_run_id` showed, if it still hashes to
    /// `expected_digest`, then retry the preparation (Approve & Run). Nothing is approved when the
    /// refusal is not the latest, the digest differs from the one shown, or the file changed since.
    pub(super) async fn approve_worktree_script(
        &mut self,
        expected_run_id: RunId,
        expected_digest: String,
    ) -> Result<(), Refusal> {
        use crate::worktree::setup_script::ShownApprovalError;
        use goat2_contracts::PreparationFailureReason;
        let not_offered = || {
            Refusal::new(
                Reason::NotAllowed,
                "Approve is only available for the setup script or hook the latest failed preparation showed.",
            )
        };
        let workspace = self
            .host
            .inner
            .store
            .card(&self.id)
            .and_then(|c| c.workspace)
            .filter(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
            .ok_or_else(not_offered)?;
        let Some((Some(reason), Some(shown))) =
            self.observed_preparation_refusal(&workspace, &expected_run_id)?
        else {
            return Err(not_offered());
        };
        if shown.digest != expected_digest {
            return Err(not_offered());
        }
        let data_dir = self.host.inner.opts.data_dir.clone();
        let project_root = std::path::PathBuf::from(&workspace.root);
        let approved = match reason {
            PreparationFailureReason::SetupScript => {
                let (Some(worktree), true) = (workspace.worktree_path.clone(), workspace.managed)
                else {
                    return Err(not_offered());
                };
                let digest = expected_digest.clone();
                tokio::task::spawn_blocking(move || {
                    crate::worktree::setup_script::approve_shown_setup_script(
                        &data_dir,
                        &project_root,
                        std::path::Path::new(&worktree),
                        &digest,
                    )
                })
                .await
                .map_err(|e| Refusal::new(Reason::Internal, e.to_string()))?
            }
            PreparationFailureReason::WorktreeHook => {
                let git = crate::worktree::git::Git::default();
                let home = goat2_engine_api::home::home_dir();
                match crate::worktree::create::resolve_post_checkout_hook(
                    &git,
                    &project_root,
                    home.as_deref(),
                )
                .await
                {
                    Ok(Some(hook)) => {
                        let digest = expected_digest.clone();
                        tokio::task::spawn_blocking(move || {
                            crate::worktree::setup_script::approve_shown_worktree_hook(
                                &data_dir,
                                &hook.repo_root,
                                crate::worktree::create::POST_CHECKOUT_HOOK,
                                &hook.path,
                                &digest,
                            )
                        })
                        .await
                        .map_err(|e| Refusal::new(Reason::Internal, e.to_string()))?
                    }
                    Ok(None) => Err(ShownApprovalError::NothingToApprove),
                    Err(e) => Err(ShownApprovalError::Store(
                        crate::worktree::setup_script::ScriptDigestError::StoreUnreadable {
                            detail: e.detail,
                        },
                    )),
                }
            }
            _ => return Err(not_offered()),
        };
        match approved {
            Ok(_) => {}
            Err(
                e @ (ShownApprovalError::Changed { .. } | ShownApprovalError::NothingToApprove),
            ) => {
                return Err(Refusal::new(Reason::NotAllowed, e.to_string()));
            }
            Err(ShownApprovalError::InvalidDigest) => return Err(not_offered()),
            Err(ShownApprovalError::Store(e)) => {
                tracing::warn!(thread = %self.id, error = ?e, "could not record a worktree script approval");
                return Err(Refusal::new(
                    Reason::Internal,
                    "Could not record the approval.",
                ));
            }
        }
        self.retry_preparation(false, Some(expected_run_id))
    }

    pub(super) fn retry_preparation(
        &mut self,
        skip_setup: bool,
        expected_run_id: Option<RunId>,
    ) -> Result<(), Refusal> {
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
        if skip_setup {
            let observed = expected_run_id
                .as_ref()
                .map(|run| self.observed_preparation_refusal(&workspace, run))
                .transpose()?
                .flatten();
            if !matches!(
                observed,
                Some((
                    Some(goat2_contracts::PreparationFailureReason::SetupScript),
                    Some(_)
                ))
            ) || workspace.worktree_path.is_none()
                || workspace.branch.is_none()
                || !workspace.managed
            {
                return Err(Refusal::new(
                    Reason::NotAllowed,
                    "Skip is only available for the failed setup script's worktree.",
                ));
            }
        }
        let mut workspace = workspace;
        workspace.preparation = Some(goat2_contracts::WorktreePreparation::Preparing);
        // After a restart the launch comes from its saved file (every option as asked), else
        // from the card. One guard: the map is never locked twice.
        let known = self
            .host
            .inner
            .forge
            .lock_workspace_strategies()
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
                    .forge
                    .lock_workspace_extras()
                    .unwrap()
                    .insert(self.id.clone(), extras);
            }
            if let Some(strategy) = strategy {
                self.host
                    .inner
                    .forge
                    .lock_workspace_strategies()
                    .unwrap()
                    .insert(self.id.clone(), strategy);
            }
        }
        self.host
            .inner
            .forge
            .lock_workspace_extras()
            .unwrap()
            .entry(self.id.clone())
            .or_default()
            .skip_setup = skip_setup;
        if self
            .append(vec![crate::worktree::wiring::workspace_changed(workspace)])
            .is_none()
        {
            return Err(Refusal::new(
                Reason::Internal,
                "Could not record the workspace retry.",
            ));
        }
        // Retry asks to continue the same queued input, also after a Stop ended the preparation.
        self.set_held(false);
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
                .forge
                .lock_workspace_strategies()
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
                setup_script_approval: None,
            }),
        );
        // A delegated child's parent hears of it, as in on_prepared (P1-01.7).
        let parent_notice =
            crate::core::child_preparation::notice(&self.id, self.parent.as_ref(), &events);
        if self.append(events).is_some()
            && let Some(notice) = parent_notice
        {
            crate::core::child_preparation::send(notice, &self.host);
        }
    }
}
