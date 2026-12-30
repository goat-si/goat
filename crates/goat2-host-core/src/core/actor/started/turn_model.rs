//! Actor methods: Turn model policy resolution, pre-send failure recording, and turn skill/sender preparation.

use super::*;
use crate::bot::capabilities::{
    effective_thread_capabilities, is_local_owner_delegated_worker_message,
};
use goat2_host_ports::bot::prompts::DELEGATED_LOCAL_HISTORY_SENDER_ADDENDUM;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

pub(in crate::core::actor) fn discover_personal_skill_roots(
    personal_skills: bool,
    data_dir: &std::path::Path,
    cwd_path: Option<&std::path::Path>,
    home_dir: Option<&std::path::Path>,
    active_source: Option<crate::skills::ActiveHarness>,
) -> Vec<crate::skills::DiscoveredSkillRoot> {
    if personal_skills {
        crate::skills::discover_skill_roots_for_driver(
            data_dir,
            cwd_path,
            home_dir,
            active_source,
            true,
        )
    } else {
        Vec::new()
    }
}

impl Actor {
    /// True iff `batch` is non-empty and consists exclusively of non-terminal PR watch progress
    /// wakes (`pr-watch:progress:`). Uses the in-memory set on the hot path and falls back to
    /// durable `LogEvent::InputAccepted` lines so a host restart between input acceptance and
    /// run start preserves `backgroundWake`.
    pub(in crate::core::actor) async fn classify_background_wake_batch(
        &mut self,
        batch: &[QueuedInput],
    ) -> bool {
        self.host.note_run_inputs(batch); // The doorbell's wake from the same sources (push/wake.rs).
        let result = if batch.is_empty()
            || !batch
                .iter()
                .all(|q| q.source == goat2_contracts::InputSource::System)
        {
            false
        } else if batch
            .iter()
            .all(|q| self.progress_wake_inputs.contains(&q.input_id))
        {
            true
        } else {
            let store = self.host.store().clone();
            let thread = self.id.clone();
            let missing: std::collections::HashSet<InputId> = batch
                .iter()
                .filter(|q| !self.progress_wake_inputs.contains(&q.input_id))
                .map(|q| q.input_id.clone())
                .collect();
            tokio::task::spawn_blocking(move || {
                let Ok(lines) = store.read_after(&thread, 0) else {
                    return false;
                };
                let mut matched = std::collections::HashSet::new();
                for line in lines {
                    if let LogEvent::InputAccepted(accepted) = line.event
                        && missing.contains(&accepted.input_id)
                        && accepted.client_request_id.starts_with("pr-watch:progress:")
                    {
                        matched.insert(accepted.input_id);
                    }
                }
                matched.len() == missing.len()
            })
            .await
            .unwrap_or(false)
        };
        for q in batch {
            self.progress_wake_inputs.remove(&q.input_id);
        }
        result
    }

    /// The bot model policy for the run starting now ([crate::bot::model_policy]): None runs the
    /// thread's own model as it is; Some((selection, None)) runs the thread's own model as the
    /// catalog verified it (its resolved slug); Some((selection, Some(why))) runs this one reply on
    /// a one-reply override or an approved backup, after the Pool brain fence confirmed this
    /// machine answers for the thread. Err is why nothing may be sent, with the model refusal
    /// when it is one.
    #[inline(never)]
    pub(in crate::core::actor) fn turn_model<'a>(
        &'a self,
        card: &'a ThreadCard,
    ) -> BoxFuture<'a, TurnModelResult> {
        Box::pin(async move {
            let batch = self.batch_from(&self.pending());
            let planned = self.policy_turn_model(card, &batch).await?;
            let own = planned.as_ref().map(|p| &p.0);
            let routed = (planned.as_ref().is_none_or(|p| p.1.is_none()) && !batch.is_empty())
                .then(|| {
                    self.host.bot_runtime().fast_route(
                        &self.host,
                        card,
                        &batch,
                        self.brief_due.is_some(),
                        own,
                    )
                })
                .flatten();
            let plan = match routed {
                Some((selection, why)) => {
                    crate::bot::output_allowed(&self.host, &self.id)
                        .await
                        .map_err(|why| (why, None))?;
                    Some((selection, Some(why)))
                }
                None => planned,
            };
            if batch.is_empty() || (self.held && self.start_only.is_none()) {
                return Ok(plan);
            }
            // Before an engine starts, on the model that will really run.
            let selection = plan
                .as_ref()
                .map_or(&card.engine.model_selection, |(selection, _)| selection);
            match self.host.thread_transfer_refusal(&self.id, selection) {
                Some(refusal) => Err((refusal.message(), None)),
                None => Ok(plan),
            }
        })
    }

    /// Remembers which sign-in the live session's turn goes to, for its tool calls.
    pub(in crate::core::actor) fn record_transfer_receiver(
        &self,
        selection: &goat2_contracts::ModelSelection,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let receiver = crate::core::google_ai_transfer::TransferReceiver {
            process_generation: session.pgen,
            selection: selection.clone(),
            fingerprint: session.transfer_fingerprint.clone(),
        };
        self.host.runtime_update(&self.id, |rt| {
            rt.transfer_receiver = Some(receiver);
            rt.transfer_session_stale = false;
        });
    }

    /// The thread holds Google Workspace data and the session was started for another account.
    pub(in crate::core::actor) fn transfer_account_changed(&self) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        if !self.host.checks_workspace_transfer(&self.id) {
            return false;
        }
        let holds_data = goat2_thread_store::off_async_workers(|| {
            self.host
                .workspace_data_of(&self.id)
                .is_ok_and(|data| !data.is_empty())
        });
        let refused_call = self
            .host
            .runtime_of(&self.id)
            .is_some_and(|rt| rt.transfer_session_stale);
        (holds_data || refused_call)
            && self
                .host
                .transfer_fingerprint(&session.provider_instance_id)
                != session.transfer_fingerprint
    }

    async fn policy_turn_model(&self, card: &ThreadCard, batch: &[QueuedInput]) -> TurnModelResult {
        use crate::bot::model_policy;
        if batch.is_empty() || (self.held && self.start_only.is_none()) {
            return Ok(None);
        }
        let model_override = batch[0].model_override.as_ref();
        if !model_policy::enabled(&self.host) {
            return match model_override {
                Some(_) => Err((
                    "The bot model policy is off on this host, so this reply's model override was not sent.".to_owned(),
                    None,
                )),
                None => Ok(None),
            };
        }
        let host = &self.host;
        let own = &card.engine.model_selection;
        let plan = match model_override {
            Some(model_override) => {
                model_policy::plan_override(own, model_override, |s| model_policy::check(host, s))
                    .map(|(selection, why)| Some((selection, Some(why))))
            }
            None => match (card.kind == ThreadKind::Bot)
                .then(|| crate::bot::registry::bot_of_thread(host, &self.id))
                .flatten()
            {
                Some(bot) => model_policy::plan_bot_turn(
                    own,
                    &bot.default_model_selection,
                    &bot.approved_fallbacks,
                    |s| model_policy::check(host, s),
                ),
                None => Ok(None),
            },
        };
        match plan {
            Ok(Some((selection, None))) => Ok(Some((selection, None))),
            Ok(Some(plan)) => {
                // The Pool's quorum fence (pool_brain): a reply on another model is still this
                // thread's reply, sent only while this machine answers for it.
                crate::bot::output_allowed(host, &self.id)
                    .await
                    .map_err(|why| (why, None))?;
                Ok(Some(plan))
            }
            Ok(None) => Ok(None),
            Err(unavailable) => Err((model_policy::describe(&unavailable), Some(unavailable))),
        }
    }

    /// `run.accepted.actualExecution` with the bot model policy on: what the live session
    /// accepted ([crate::bot::model_policy::actual_execution]).
    pub(in crate::core::actor) fn actual_execution(
        &self,
        settings: &TurnSettings,
        fallback_reason: Option<goat2_contracts::FallbackReason>,
    ) -> Option<Box<goat2_contracts::ActualExecution>> {
        let fast = goat2_host_ports::bot::fast_route::fast_why(fallback_reason.as_ref()).is_some();
        if !fast && !crate::bot::model_policy::enabled(&self.host) {
            return None;
        }
        let provider = &self.session.as_ref()?.provider_instance_id;
        let machine = self
            .host
            .inner
            .mesh
            .machine()
            .and_then(Result::ok)
            .map(|m| m.node_id);
        Some(Box::new(crate::bot::model_policy::actual_execution(
            &settings.model_selection,
            provider,
            machine,
            fallback_reason,
        )))
    }

    /// The engine never got the inputs: record a failed run whose inputs wait behind a resend
    /// request (resend or drop), visible and kept across a restart, so they are not retried in a
    /// loop. Resend is safe: nothing reached the engine.
    #[inline(never)]
    pub(in crate::core::actor) fn fail_before_send<'a>(
        &'a mut self,
        permit: RunPermit,
        reason: &'a str,
    ) -> BoxFuture<'a, ()> {
        self.fail_before_send_with(permit, reason, None)
    }

    /// [Self::fail_before_send] recording the model refusal it failed on (bot model policy).
    #[inline(never)]
    pub(in crate::core::actor) fn fail_before_send_with<'a>(
        &'a mut self,
        permit: RunPermit,
        reason: &'a str,
        unavailable: Option<Box<goat2_contracts::ModelUnavailable>>,
    ) -> BoxFuture<'a, ()> {
        Box::pin(self.fail_before_send_with_inner(permit, reason, unavailable))
    }

    pub(super) async fn fail_before_send_with_inner(
        &mut self,
        permit: RunPermit,
        reason: &str,
        unavailable: Option<Box<goat2_contracts::ModelUnavailable>>,
    ) {
        let batch = self.batch_from(&self.pending());
        let selected = self.start_only.take().is_some();
        // A missing worktree that could not be restored: the hold and the run say why.
        let restore_failure = self.restore_failure.take();
        // Nothing left to run (the person cancelled the inputs while the engine was starting):
        // no run is written, as in begin_run. A resend request would have nothing to hold.
        if batch.is_empty() {
            drop(permit);
            self.phase = Phase::Idle;
            return;
        }
        let run_id = RunId::new(new_id("run"));
        let input_ids: Vec<InputId> = batch.iter().map(|q| q.input_id.clone()).collect();
        let is_background_wake = self.classify_background_wake_batch(&batch).await;
        self.host.runtime_update(&self.id, |rt| {
            rt.latest_run_background_wake = is_background_wake;
        });
        // Held behind a resend request the person answers: no guard line for them.
        crate::bot::inputs_dropped(&self.host, &run_id, &input_ids);
        // Clear any live running items so no pending handoff card ever dangles, while preserving
        // `fold.pending_handoff` so Resend (or a follow-up switch) still delivers the conversation
        // context on a fresh session (GOAT 1 ProviderHandoffPending.ts:17-27).
        self.host
            .running_items_end(&self.id, &self.outlived_items());
        let reason = match &restore_failure {
            Some(why) => format!("{reason}; the missing worktree could not be restored: {why}"),
            None => reason.to_owned(),
        };
        let written = self.append(vec![
            LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids,
                generation: self.host.inner.opts.host_generation,
                engine_ref: None,
            }),
            match &unavailable {
                // The bot model policy refused the model: say so, not that the engine failed.
                Some(_) => model_refused_hold(&run_id),
                None => {
                    let ctx = restore_failure
                        .map(|why| format!("GOAT could not restore the missing worktree: {why}"));
                    start_failed_hold(&run_id, Some(ctx.as_deref().unwrap_or(&reason)))
                }
            },
            LogEvent::RunFinished(RunFinished {
                stopped_by: None,
                token_usage: None,
                run_id: run_id.clone(),
                outcome: RunOutcome::Failed,
                reason: Some(reason.clone()),
                model_unavailable: unavailable,
            }),
        ]);
        if selected
            && written.is_some()
            && let Some(reply) = self.start_reply.take()
        {
            let _ = reply.send(Ok(Some(run_id.clone())));
        }
        drop(permit);
        self.phase = Phase::Idle;
        self.host.runtime_update(&self.id, |rt| {
            rt.report = None;
            rt.notified.clear();
            rt.last_answer.clear();
        });
        self.settle_after_run_ended(&run_id, &RunOutcome::Failed, &RunSteers::default());
        self.last_run_end = Some((run_id.clone(), RunOutcome::Failed, RunSteers::default()));
        self.after_run(Some(run_id), ChildResultStatus::Failed, Some(&reason))
            .await;
    }

    /// Applies `$skill` turn injection (built-in named skills + host global skills +
    /// workspace/user global skills) and `[GOAT: ...]` sender attribution to each engine input
    /// before dispatch. Persisted `InputAccepted.text` is never mutated.
    ///
    /// Preserves any leading `<side_chat>` prefix produced by `side_chat::engine_inputs` while
    /// scanning `$skill` mentions strictly from the authored `QueuedInput::text` (never from
    /// `<parent_thread>` reference blocks).
    pub(in crate::core::actor) async fn apply_turn_skills_and_sender(
        &self,
        cwd: &str,
        batch: &[QueuedInput],
        inputs: &mut [crate::engine::EngineInput],
    ) -> bool {
        if batch.is_empty() || inputs.is_empty() {
            return false;
        }
        // Capture the trusted original before skill bodies, sender notes, screen context, or
        // side-chat/fork material can be interpreted as part of the author's message.
        let personal_skills = effective_thread_capabilities(&self.host, &self.id).personal_skills;
        // Listing them can start a process, so only a message that names a skill asks for them.
        let names_a_skill =
            (batch.iter()).any(|q| !goat2_engine_api::native_skill_mentions(&q.text).is_empty());
        let asks = personal_skills && names_a_skill;
        let snapshot = if let Some(session) = self.session.as_ref().filter(|_| asks) {
            // Discovery failing or stalling (a hung network folder) leaves the input as written,
            // with no native dispatch: the turn never waits on it past the deadline.
            tokio::time::timeout(
                NATIVE_SKILL_DISCOVERY_DEADLINE,
                session.session.native_skill_snapshot(),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
        } else {
            None
        };
        let native_names: Vec<String> = snapshot
            .as_ref()
            .map(|s| s.0.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        for input in inputs.iter_mut() {
            input.native_skills = snapshot.clone();
        }
        let settings = self.host.inner.settings.get();
        let skills = self.host.inner.skills.clone();
        let data_dir = self.host.inner.opts.data_dir.clone();
        let home_dir = self.host.inner.opts.skills_home_dir.clone();
        let cwd_path = (!cwd.is_empty()).then(|| std::path::PathBuf::from(cwd));
        // B-14: a skill the bot may not load is never read into a turn (checked by its own name).
        let card = self.card();
        let scope = card
            .as_ref()
            .map(|c| crate::bot::tools::skill_scope(&self.host, c))
            .unwrap_or_default();
        let disabled_global = settings.disabled_global_skills.clone();
        let disabled_builtin = settings.disabled_built_in_skills.clone();
        let active_source = card
            .as_ref()
            .and_then(|c| {
                self.host
                    .inner
                    .providers
                    .harness_of(c.engine.provider_instance_id.as_str())
            })
            .or_else(|| {
                self.session
                    .as_ref()
                    .and_then(|s| crate::skills::skill_source_for_driver(s.driver.driver_kind()))
            });
        let context_gate = super::ContextRecordGate::of(&self.host, &self.id);
        let trusted_record_slices: Vec<&[goat2_contracts::ComposerContextRecord]> = batch
            .iter()
            .map(|q| {
                if context_gate.delivers(q) {
                    q.context_records.as_slice()
                } else {
                    &[]
                }
            })
            .collect();
        let (resolved_remote_threads, provenances) = tokio::join!(
            crate::mcp::remote_dispatch::resolve_remote_thread_contexts_for_batch(
                &self.host,
                &self.id,
                &trusted_record_slices,
            ),
            goat2_host_ports::core::channel_provenance::of_batch(&self.host, &self.id, batch),
        );
        let pairs: Vec<_> = batch
            .iter()
            .zip(inputs.iter())
            .zip(resolved_remote_threads)
            .zip(provenances)
            .map(|(((q, eng), resolved), prov)| {
                let delegated_local_history = card
                    .as_ref()
                    .is_some_and(|c| is_local_owner_delegated_worker_message(&self.host, c, q));
                (eng.clone(), resolved, delegated_local_history, prov)
            })
            .collect();
        let (store, thread) = (self.host.inner.store.clone(), self.id.clone());
        let quoted = batch.to_vec();
        let mut transformed_inputs = Vec::with_capacity(batch.len());
        let transformed = tokio::task::spawn_blocking(move || {
            let quotes = goat2_host_ports::core::quoted_message::prompt_blocks(
                store.as_ref(),
                &thread,
                &quoted,
            );
            let effective_cwd =
                crate::skills::effective_workspace_cwd(cwd_path.as_deref(), home_dir.as_deref());
            let discovered_roots = discover_personal_skill_roots(
                personal_skills,
                &data_dir,
                cwd_path.as_deref(),
                home_dir.as_deref(),
                active_source,
            );
            let ctx = crate::skills::TurnSkillContext {
                disabled_global_skills: &disabled_global,
                disabled_built_in_skills: &disabled_builtin,
                search_roots: &[],
                discovered_roots: &discovered_roots,
                workspace_boundary: effective_cwd,
                skill_scope: Some(&scope),
            };
            for (
                (q, (mut eng, resolved_threads, delegated_local_history, external_provenance)),
                quote,
            ) in quoted.into_iter().zip(pairs).zip(quotes)
            {
                let (range, can_dispatch) = prepare_turn_source(&mut eng, &q.text);
                let allow = is_trusted_context_input(&q);
                let eligible: Vec<String> = goat2_engine_api::native_skill_mentions(&q.text)
                    .into_iter()
                    .filter(|(_, name)| can_dispatch && native_names.iter().any(|n| n == name))
                    .map(|(_, name)| name.to_owned())
                    .collect();
                let skill_text = if !allow {
                    String::new()
                } else if personal_skills {
                    skills.turn_skill_prefix_excluding(&q.text, &ctx, crate::mcp::listed, &eligible)
                } else {
                    skills.turn_builtin_skill_prefix(&q.text, &ctx, crate::mcp::listed)
                };
                let note = crate::core::instructions::with_message_sender_note(
                    &crate::core::instructions::MessageSender::from_queued(&q, external_provenance),
                    "",
                );
                let mut added = String::new();
                if !note.is_empty() {
                    added.push_str(&note);
                    if delegated_local_history {
                        added.push(' ');
                        added.push_str(DELEGATED_LOCAL_HISTORY_SENDER_ADDENDUM);
                    }
                    added.push_str("\n\n");
                }
                if !skill_text.is_empty() {
                    added.push_str(&skill_text);
                    added.push_str("\n\n");
                }
                let insertion = range.as_ref().map_or(0, |r| r.start);
                eng.text.insert_str(insertion, &added);
                if let Some(authored) = &mut eng.authored_range {
                    authored.start += added.len();
                    authored.end += added.len();
                }
                eng.source_range = range.map(|r| r.start + added.len()..r.end + added.len());
                let mut push_block = |block: &str| {
                    if !eng.text.is_empty() {
                        eng.text.push_str("\n\n");
                    }
                    eng.text.push_str(block);
                };
                if context_gate.delivers(&q)
                    && !q.context_records.is_empty()
                    && let Some(block) =
                        crate::screen::format_context_records_for_prompt_with_threads(
                            &q.context_records,
                            &resolved_threads,
                        )
                {
                    push_block(&block);
                }
                if let Some(block) = quote {
                    push_block(&block);
                }
                transformed_inputs.push((eng, !skill_text.is_empty() || !eligible.is_empty()));
            }
            transformed_inputs
        })
        .await;
        let mut skills_injected = false;
        if let Ok(texts) = transformed {
            for (eng, (updated, used_skill)) in inputs.iter_mut().zip(texts) {
                *eng = updated;
                skills_injected |= used_skill;
            }
        }
        skills_injected
    }
}
