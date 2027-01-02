use std::borrow::Cow;

use super::*;

pub fn apply(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine) {
    // A fold from an older build tracked no native agents: tracking starts at the first line this
    // fold applies (C5-8; the UI shows the history as partial while this is above 1).
    if fold.native_agents_from.is_none() {
        fold.native_agents_from = Some(line.seq);
    }
    apply_event(card, fold, line);
    // Every input.delivered ends a start admission, whatever the outcome: a declined delivery
    // puts the input back in the queue, waiting (lane C contract rule).
    if let LogEvent::InputDelivered(e) = &line.event {
        fold.starting_input_ids.retain(|id| id != &e.input_id);
    }
    // An input admitted to start stays in startingInputIds only while it is queued and not yet
    // carried by a run (run.started, a steer, a delivery, a cancel or a hold all end it).
    if !fold.starting_input_ids.is_empty() {
        let (queued, active) = (&fold.queued_inputs, &fold.active_run_input_ids);
        fold.starting_input_ids
            .retain(|id| queued.iter().any(|q| &q.input_id == id) && !active.contains(id));
    }
}

fn apply_event(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine) {
    match &line.event {
        LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_) | LogEvent::SecretScrubbed(_) => {}
        // Grows, except by what a person cleared. A thread of unknown content stays unknown until its
        // history was checked.
        LogEvent::GoogleWorkspaceData(e) => {
            if e.history_checked || fold.google_workspace_connectors.is_some() {
                let set = fold.google_workspace_connectors.get_or_insert_default();
                set.retain(|connector| !e.cleared.contains(connector));
                set.extend(e.connectors.iter().cloned());
                set.sort();
                set.dedup();
            }
        }
        LogEvent::GoalUpdated(e) => card.goal = e.goal.clone(),
        LogEvent::SessionCleared(_) => {
            card.persistence_paused_run_id = None;
            card.engine_ref = None;
            card.context_usage = None;
            card.goal = None;
            card.has_delivered_conversation = Some(false);
            fold.pending_handoff = None;
            if let Some(bs) = fold.branch_state.as_mut() {
                bs.pending_carryover = None;
            }
        }
        LogEvent::BranchSwitched(e) => {
            card.persistence_paused_run_id = None;
            card.engine_ref = e.engine_ref.clone();
            card.context_usage = None;
            card.goal = None;
            card.has_delivered_conversation = Some(e.active_head_run_id.is_some());
            fold.pending_handoff = None;
            let prev_count = fold.branch_state.as_ref().map_or(0, |b| b.switch_count);
            let pending_carryover = if e.execution_mode == BranchExecutionMode::ContextCarryover {
                e.active_head_run_id
                    .clone()
                    .map(|target_head_run_id| PendingBranchCarryover {
                        branch_seq: line.seq,
                        target_head_run_id,
                    })
            } else {
                None
            };
            fold.branch_state = Some(BranchFoldState {
                active_head_run_id: e.active_head_run_id.clone(),
                pending_carryover,
                switch_count: prev_count.saturating_add(1),
            });
        }
        // G16 (C5-24): the engine follows the move, the old native session never resumes (the
        // next run.started records the new engine ref), and the move waits in pendingHandoff
        // until the handoff item with its id settles. Consecutive moves before a turn runs
        // (A -> B -> C or A -> B -> A) supersede the pending handoff id while preserving the
        // original source provider/model from A. A failed handoff does not undo the move.
        LogEvent::ProviderSwitched(e) => {
            card.persistence_paused_run_id = None;
            let origin = fold.pending_handoff.take();
            card.engine.provider_instance_id = e.provider_instance_id.clone();
            card.engine.model_selection = e.model_selection.clone();
            card.engine_ref = None;
            let (from_provider_instance_id, from_model_selection) = match origin {
                Some(prev) => (prev.from_provider_instance_id, prev.from_model_selection),
                None => (
                    e.from_provider_instance_id.clone(),
                    e.from_model_selection.clone(),
                ),
            };
            fold.pending_handoff = Some(PendingHandoff {
                context_handoff_id: e.context_handoff_id.clone(),
                from_provider_instance_id,
                from_model_selection,
                to_provider_instance_id: e.provider_instance_id.clone(),
                strategy: e.strategy.clone(),
                at: line.at.clone(),
            });
            if let Some(bs) = fold.branch_state.as_mut() {
                bs.pending_carryover = None;
            }
        }
        // The steer send boundary: the input leaves the queue and waits in pendingSteers until
        // input.delivered {as: steer} settles it or its run ends (then it is held for resend).
        LogEvent::InputSteering(e) => {
            if let Some(input) = take_queued(fold, &e.input_id) {
                fold.pending_steers.push(input);
            }
        }
        // The engine confirmed it consumed an accepted steer during the active run: remove it
        // from steeredInputs so a later crash/restart does not treat it as unread.
        LogEvent::InputSteerRead(e) => {
            fold.steered_inputs.retain(|q| q.input_id != e.input_id);
        }
        LogEvent::ThreadChanged(e) => {
            if let Some(parent) = &e.organized_parent_thread_id {
                card.organized_parent_thread_id = Some(parent.clone());
            }
            if let Some(project) = &e.project_id {
                card.project_id = project.clone();
            }
            if let Some(registration) = &e.child_registration {
                fold.running_child_registrations
                    .retain(|r| r.child_thread_id != registration.child_thread_id);
                fold.running_child_registrations.push(registration.clone());
            }
            if let Some(report) = &e.report {
                fold.report = report.clone();
            }
            if let Some(pending) = &e.title_regeneration {
                card.title_regeneration = Some(pending.clone());
            }
            if let Some(result) = &e.last_title_regeneration {
                if card
                    .title_regeneration
                    .as_ref()
                    .is_some_and(|p| p.request_id == result.request_id)
                {
                    card.title_regeneration = None;
                }
                card.last_title_regeneration = Some(result.clone());
            }
            if let Some(id) = &e.provider_instance_id {
                if id != &card.engine.provider_instance_id {
                    card.persistence_paused_run_id = None;
                }
                card.engine.provider_instance_id = id.clone();
            }
            if let Some(title) = &e.title {
                card.title = clamp_chars(title, CARD_TITLE_MAX_CHARS);
            }
            if let Some(selection) = &e.model_selection {
                if selection != &card.engine.model_selection {
                    card.persistence_paused_run_id = None;
                }
                card.engine.model_selection = selection.clone();
            }
            if let Some(mode) = &e.runtime_mode {
                card.engine.runtime_mode = mode.clone();
            }
            if let Some(mode) = &e.interaction_mode {
                card.engine.interaction_mode = Some(mode.clone());
            }
            if let Some(mode) = &e.follow_up_mode {
                card.follow_up_mode = mode.clone();
            }
            if let Some(archived_at) = &e.archived_at {
                card.archived_at = archived_at.clone();
            }
            if let Some(value) = &e.pinned_at {
                card.pinned_at = value.clone();
            }
            if let Some(value) = &e.pin_order_key {
                card.pin_order_key = value.clone();
            }
            if let Some(value) = &e.workspace {
                card.workspace = value.clone();
            }
            if let Some(value) = &e.snoozed_until {
                card.snoozed_until = value.clone();
            }
            if let Some(value) = &e.snoozed_at {
                card.snoozed_at = value.clone();
            }
            if let Some(value) = &e.last_snooze_wake_at {
                card.last_snooze_wake_at = value.clone();
            }
            if let Some(value) = &e.settled_at {
                card.settled_at = value.clone();
            }
            if let Some(value) = &e.unsettled_at {
                card.unsettled_at = value.clone();
            }
            if let Some(value) = &e.settled_override {
                card.settled_override = value.clone();
            }
            if let Some(value) = &e.auto_settle_disabled_at {
                card.auto_settle_disabled_at = value.clone();
            }
            if let Some(value) = &e.forked_from {
                card.forked_from = value.clone();
            }
            if let Some(value) = &e.title_source {
                card.title_source = value.clone();
            }
            if let Some(value) = &e.parent {
                card.parent = value.clone();
            }
            if let Some(value) = &e.launched_by {
                card.launched_by = value.clone();
            }
            if let Some(value) = &e.kind {
                card.kind = value.clone();
            }
            // B-08: the fence only goes up (an unknown value counts as fenced).
            if let Some(fence) = &e.execution_fence
                && card.execution_fence.is_none()
            {
                card.execution_fence = fence.clone();
            }
            if let Some(stamp) = &e.bot_api_origin {
                card.bot_api_origin = Some(stamp.clone());
            }
            if let Some(client) = &e.origin_client {
                card.origin_client = Some(client.clone());
            }
            if let Some(job) = &e.external_job_id {
                card.external_job_id = Some(job.clone());
            }
        }
        LogEvent::InputAccepted(e) => {
            card.persistence_paused_run_id = None;
            if e.from.is_human() {
                record_activity(card, &line.at);
            }
            fold.counters.inputs += 1;
            let known = fold.queued_inputs.iter().any(|q| q.input_id == e.input_id)
                || fold.steered_inputs.iter().any(|q| q.input_id == e.input_id)
                || fold.pending_steers.iter().any(|q| q.input_id == e.input_id)
                || fold
                    .held_inputs
                    .iter()
                    .any(|h| h.inputs.iter().any(|q| q.input_id == e.input_id));
            if !known {
                // C5-34: any source (person, child result, system) moves it.
                card.latest_user_message_at = iso(&line.at);
                fold.queued_inputs.push(QueuedInput {
                    // C5-43b: the sender note travels with the queued input (steer, holds, resend,
                    // checkpoints), so one delivered after a restart still names its sender.
                    created_by: e.created_by.clone(),
                    sender_thread_id: e.sender_thread_id.clone(),
                    creation_source: e.creation_source.clone(),
                    input_id: e.input_id.clone(),
                    text: e.text.clone(),
                    mode: e.mode.clone(),
                    source: e.from.clone(),
                    attachments: e.attachments.clone(),
                    context_records: e.context_records.clone(),
                    model_override: e.model_override.clone(),
                    quoted_message: e.quoted_message.clone(),
                });
                if e.starts_run {
                    fold.starting_input_ids.push(e.input_id.clone());
                }
            }
        }
        LogEvent::InputChanged(e) => {
            if e.starts_run == Some(false) {
                fold.starting_input_ids.retain(|id| id != &e.input_id);
            }
            if e.cancelled == Some(true) {
                take_queued(fold, &e.input_id);
            } else if let Some(pos) = fold
                .queued_inputs
                .iter()
                .position(|q| q.input_id == e.input_id)
            {
                if let Some(text) = &e.text {
                    fold.queued_inputs[pos].text = text.clone();
                    // Replacing a queued input's text drops its previous structured context
                    // records so a mention removed during edit never stays active as a binding
                    // hint or prompt block.
                    fold.queued_inputs[pos].context_records.clear();
                    // C5-34: replacing a queued input's text moves it (v1 message.updated).
                    card.latest_user_message_at = iso(&line.at);
                }
                if let Some(mode) = &e.mode {
                    fold.queued_inputs[pos].mode = mode.clone();
                }
                if let Some(to) = e.position {
                    let item = fold.queued_inputs.remove(pos);
                    let to = (to as usize).min(fold.queued_inputs.len());
                    fold.queued_inputs.insert(to, item);
                }
            }
        }
        LogEvent::InputDelivered(e) => match e.outcome {
            DeliveryOutcome::Accepted => {
                let taken = if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id).or_else(|| take_queued(fold, &e.input_id))
                } else {
                    take_queued(fold, &e.input_id)
                };
                let is_deferred_control = taken.as_ref().is_some_and(|input| {
                    let structured =
                        !input.attachments.is_empty() || !input.context_records.is_empty();
                    ordinary_input(card, &input.text, structured) == Some(false)
                        || (!structured && is_deferred_control_slash_command(&input.text))
                });
                note_delivery(card, taken.as_ref(), &e.delivered_as);
                // An accepted steer is kept until the next run.started: the engine can still
                // cancel it, and then it comes back as a followup (owner decision 2026-11-29).
                if e.delivered_as == DeliveredAs::Steer
                    && let Some(input) = taken
                {
                    fold.steered_inputs.push(input);
                }
                if e.delivered_as != DeliveredAs::Steer && is_active(fold, &e.run_id) {
                    fold.active_run_reached_engine = true;
                    // Clear pending Track B branch carryover only on confirmed delivery of an
                    // ordinary turn input belonging to this active run (never on control slash
                    // commands like `/compact` or `/status`, goal-only `RunAccepted`, or declined starts).
                    if e.delivered_as == DeliveredAs::Turn
                        && fold.active_run_input_ids.contains(&e.input_id)
                        && !is_deferred_control
                        && let Some(bs) = fold.branch_state.as_mut()
                        && bs.pending_carryover.is_some()
                    {
                        bs.pending_carryover = None;
                    }
                }
            }
            DeliveryOutcome::Declined => {
                fold.active_run_input_ids.retain(|id| id != &e.input_id);
                // Declined in its send window: back to the FRONT of the queue with its original
                // mode (the agreed contract: it was the input being delivered, so it goes next). Its
                // old queue position is not kept; with [a, b] and b steered, a declined b gives [b, a].
                let pending = if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id)
                } else {
                    None
                };
                if let Some(input) = pending {
                    fold.queued_inputs.insert(0, input);
                }
                // Declined while still queued: it stays queued. Declined after the engine had
                // accepted it (a cancelled steer): back to the END of the queue as a followup,
                // like v1 re-dispatching the same message (Orchestrator.ts:5004-5030).
                if e.delivered_as == DeliveredAs::Steer
                    && !fold.queued_inputs.iter().any(|q| q.input_id == e.input_id)
                    && let Some(pos) = fold
                        .steered_inputs
                        .iter()
                        .position(|q| q.input_id == e.input_id)
                {
                    let mut input = fold.steered_inputs.remove(pos);
                    input.mode = InputMode::Followup;
                    fold.queued_inputs.push(input);
                }
            }
            DeliveryOutcome::Refused => {
                // Fails closed: the input leaves the queue and is never retried.
                fold.active_run_input_ids.retain(|id| id != &e.input_id);
                take_queued(fold, &e.input_id);
                if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id);
                }
            }
            DeliveryOutcome::KnownUnknown | DeliveryOutcome::Unknown(_) => {
                fold.active_run_input_ids.retain(|id| id != &e.input_id);
                // Only a steer outcome settles a pending steer; a turn (or an unknown 'as', folded
                // as a turn) leaves it in its send window for its own outcome or the run's end.
                let taken = if e.delivered_as == DeliveredAs::Steer {
                    take_pending_steer(fold, &e.input_id)
                        .or_else(|| take_queued(fold, &e.input_id))
                        .or_else(|| {
                            fold.steered_inputs
                                .iter()
                                .position(|q| q.input_id == e.input_id)
                                .map(|i| fold.steered_inputs.remove(i))
                        })
                } else {
                    take_queued(fold, &e.input_id)
                };
                if let Some(input) = taken {
                    let i = ensure_resend(fold, &e.run_id, &line.at);
                    fold.held_inputs[i].inputs.push(input);
                }
            }
        },
        LogEvent::RunStarted(e) => {
            card.persistence_paused_run_id = None;
            if card.kind != ThreadKind::Bot {
                record_activity(card, &line.at);
            }
            fold.report = None;
            fold.active_run_id = Some(e.run_id.clone());
            // C5-25: the line's own `at`, copied exactly. `LogLine.at` is unchecked, so a
            // malformed legacy value leaves the start unknown instead of an invalid IsoDateTime.
            fold.active_run_started_at = iso(&line.at);
            fold.active_run_input_ids = e.input_ids.clone();
            fold.active_run_reached_engine = false;
            // Steers of earlier runs can no longer come back.
            fold.steered_inputs.clear();
            fold.counters.runs += 1;
            if let Some(engine_ref) = &e.engine_ref {
                card.engine_ref = Some(engine_ref.clone());
            }
            if let Some(bs) = fold.branch_state.as_mut() {
                bs.active_head_run_id = Some(e.run_id.clone());
            }
        }
        LogEvent::RunAccepted(e) => {
            if is_active(fold, &e.run_id) {
                fold.active_run_reached_engine = true;
                // Older logs can contain run.accepted without the later delivery record. Until
                // that record (or a completed user item) proves the payload, do not call such
                // a history empty.
                if card.has_delivered_conversation == Some(false)
                    && fold
                        .queued_inputs
                        .iter()
                        .filter(|q| fold.active_run_input_ids.contains(&q.input_id))
                        .any(|q| {
                            ordinary_input(
                                card,
                                &q.text,
                                !q.attachments.is_empty() || !q.context_records.is_empty(),
                            ) != Some(false)
                        })
                {
                    card.has_delivered_conversation = None;
                }
            }
        }
        LogEvent::ItemCompleted(e) => {
            fold.counters.items += 1;
            if let TurnItemBody::UserMessage {
                text, attachments, ..
            } = &e.item.body
                && ordinary_input(card, text, !attachments.is_empty()) == Some(true)
            {
                card.has_delivered_conversation = Some(true);
            }
            // The handoff item of the pending move settles it (ready or failed); one with
            // another id only records its own item.
            if let TurnItemBody::Handoff {
                context_handoff_id,
                handoff_status: HandoffStatus::Ready | HandoffStatus::Failed,
                ..
            } = &e.item.body
                && fold
                    .pending_handoff
                    .as_ref()
                    .is_some_and(|p| &p.context_handoff_id == context_handoff_id)
            {
                fold.pending_handoff = None;
            }
            note_native_agent(card, fold, line, e);
            // A late item (its run already finished, e.g. a background subagent) is kept in the
            // log under its origin run but changes neither the restart evidence nor the excerpt,
            // so it cannot replace a newer run's answer.
            if is_active(fold, &e.run_id) {
                fold.active_run_reached_engine = true;
                if let TurnItemBody::AssistantMessage { phase, text, .. } = &e.item.body
                    && !(card.kind == ThreadKind::Bot && is_working_note(phase.as_ref()))
                {
                    note_excerpt(card, text, &line.at);
                }
            }
        }
        LogEvent::RequestOpened(e) => {
            // An engine request is evidence the run reached the engine; the host's own resend
            // request (start failure, unknown steer) is not.
            if e.kind != RequestKind::Resend
                && e.run_id.as_ref().is_some_and(|run| is_active(fold, run))
            {
                fold.active_run_reached_engine = true;
            }
            if let Some(existing) = fold
                .open_requests
                .iter_mut()
                .find(|r| r.request_id == e.request_id)
            {
                if e.response_mode == Some(RequestResponseMode::Message)
                    && e.resumed_after_restart == Some(true)
                {
                    let opened_at = existing.opened_at.clone();
                    *existing = e.clone();
                    existing.opened_at = opened_at;
                }
            } else {
                let mut request = e.clone();
                request.opened_at = Some(line.at.clone());
                fold.open_requests.push(request);
            }
        }
        LogEvent::RequestResolved(e) => {
            fold.open_requests.retain(|r| r.request_id != e.request_id);
            if let Some(i) = fold
                .held_inputs
                .iter()
                .position(|h| h.request_id == e.request_id)
            {
                let hold = fold.held_inputs.remove(i);
                if e.outcome == RequestOutcome::Resend {
                    let mut inputs = hold.inputs;
                    inputs.append(&mut fold.queued_inputs);
                    fold.queued_inputs = inputs;
                }
            }
        }
        LogEvent::RunFinished(e) => {
            // The run's native agents that never reported an end end with it (late items for
            // them still update their entry afterwards). A newer build's status is left as is.
            for agent in fold
                .native_agents
                .iter_mut()
                .filter(|a| a.run_id == e.run_id)
            {
                if matches!(
                    agent.status,
                    TurnItemStatus::Idle
                        | TurnItemStatus::Pending
                        | TurnItemStatus::Running
                        | TurnItemStatus::Waiting
                ) {
                    agent.status = TurnItemStatus::Interrupted;
                }
            }
            if card.kind != ThreadKind::Bot
                || matches!(e.outcome, RunOutcome::Failed | RunOutcome::KnownUnknown)
            {
                record_activity(card, &line.at);
            }
            card.latest_run_completed_at = Some(line.at.clone());
            card.latest_run_outcome = Some(match (&e.outcome, &e.stopped_by) {
                (RunOutcome::Interrupted, Some(StoppedBy::Person)) => {
                    LatestRunOutcome::StoppedByPerson
                }
                (RunOutcome::Interrupted, Some(StoppedBy::ToolsChanged)) => {
                    LatestRunOutcome::ToolsChanged
                }
                (RunOutcome::Completed, _) => LatestRunOutcome::Completed,
                (RunOutcome::Failed, _) => LatestRunOutcome::Failed,
                (RunOutcome::Interrupted, _) => LatestRunOutcome::Interrupted,
                (RunOutcome::KnownUnknown | RunOutcome::Unknown(_), _) => {
                    LatestRunOutcome::KnownUnknown
                }
            });
            card.latest_run_reason = e
                .reason
                .as_deref()
                .map(|r| clamp_chars(r, goat2_contracts::limits::LATEST_RUN_REASON_MAX_CHARS));
            if is_active(fold, &e.run_id) {
                card.persistence_paused_run_id = (e.outcome == RunOutcome::Interrupted
                    && e.stopped_by == Some(StoppedBy::PersistencePause)
                    && fold.active_run_reached_engine
                    && card.engine_ref.is_some()
                    && card.engine.model_selection.persistence_mode() == Some(true))
                .then(|| e.run_id.clone());
                if let Some(usage) = &e.token_usage {
                    card.context_usage = Some(usage.clone());
                }
                let run_inputs = std::mem::take(&mut fold.active_run_input_ids);
                // The host opens resend:<runId> just before run.finished when the engine could not
                // start the run (start failure or a declined start): nothing reached the engine, so
                // the inputs wait for the person's resend or drop instead of staying queued forever.
                let resend_open = fold
                    .open_requests
                    .iter()
                    .any(|r| r.request_id == resend_request_id(&e.run_id));
                if fold.active_run_reached_engine {
                    for id in &run_inputs {
                        take_queued(fold, id);
                    }
                } else if matches!(e.outcome, RunOutcome::KnownUnknown | RunOutcome::Unknown(_))
                    || resend_open
                {
                    let held: Vec<QueuedInput> = run_inputs
                        .iter()
                        .filter_map(|id| take_queued(fold, id))
                        .collect();
                    let i = ensure_resend(fold, &e.run_id, &line.at);
                    fold.held_inputs[i].inputs.extend(held);
                }
                if matches!(e.outcome, RunOutcome::KnownUnknown | RunOutcome::Unknown(_)) {
                    ensure_resend(fold, &e.run_id, &line.at);
                }
                // Steers still in their send window may have reached the engine: held for the
                // person to resend or drop, never delivered again by themselves.
                if !fold.pending_steers.is_empty() {
                    let pending = std::mem::take(&mut fold.pending_steers);
                    let i = ensure_resend(fold, &e.run_id, &line.at);
                    fold.held_inputs[i].inputs.extend(pending);
                }
                fold.active_run_id = None;
                fold.active_run_started_at = None;
                fold.active_run_reached_engine = false;
                fold.last_run_outcome = Some(e.outcome.clone());
                fold.last_settled_turn_id = Some(e.run_id.clone());
            }
        }
        LogEvent::ChildStarted(e) => {
            // The bot's own record of its children (the host reports unreported ones at restart).
            // The card's ChildCounts are derived by the store from the children themselves.
            if !fold.running_child_ids.contains(&e.child_thread_id) {
                fold.running_child_ids.push(e.child_thread_id.clone());
            }
            if !fold
                .running_child_registrations
                .iter()
                .any(|r| r.child_thread_id == e.child_thread_id)
            {
                fold.running_child_registrations.push(ChildRegistration {
                    child_thread_id: e.child_thread_id.clone(),
                    accepted_inputs_before: None,
                });
            }
        }
        LogEvent::ChildReported(e) => {
            fold.running_child_ids.retain(|id| id != &e.child_thread_id);
            fold.running_child_registrations
                .retain(|r| r.child_thread_id != e.child_thread_id);
        }
        LogEvent::UserNotified(e) => {
            note_excerpt(card, &e.text, &line.at);
        }
    }
    card.applied_seq = line.seq;
    // Marking what a thread holds or lost is bookkeeping: an old thread keeps its place in every list.
    if !matches!(
        line.event,
        LogEvent::GoogleWorkspaceData(_) | LogEvent::SecretScrubbed(_)
    ) {
        card.updated_at = line.at.clone();
    }
    refresh_status(card, fold);
}

/// A bot's words to itself between its work: a bot chat never shows them.
pub(crate) fn is_working_note(phase: Option<&AssistantMessagePhase>) -> bool {
    matches!(
        phase,
        Some(AssistantMessagePhase::Commentary | AssistantMessagePhase::PartialAnswer)
    )
}

/// The card's excerpt of `text`, cut as plain text: no list could read a mark that was cut in half.
/// A message that is only leaked engine directives says nothing, so the last answer stays.
fn note_excerpt(card: &mut ThreadCard, text: &str, at: &str) {
    let shown = match goat2_contracts::leaf_directives::strip_leaf_directives(text, false) {
        Cow::Owned(rest) if rest.trim().is_empty() => return,
        // The line break before a directive goes with it.
        Cow::Owned(rest) => Cow::Owned(rest.trim_end().to_owned()),
        whole => whole,
    };
    let shown = goat2_contracts::inline_marks::strip_inline_marks(&shown);
    if card.kind == ThreadKind::Bot {
        // Only visible words move a bot in the roster. A run can end silently after a real result.
        let Some(reply) = silence::visible_bot_reply(&shown) else {
            return;
        };
        record_activity(card, at);
        card.latest_answer_excerpt = clamp_chars(&reply, CARD_EXCERPT_MAX_CHARS);
    } else {
        card.latest_answer_excerpt = clamp_chars(&shown, CARD_EXCERPT_MAX_CHARS);
    }
}
