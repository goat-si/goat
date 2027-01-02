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
    // puts the input back in the queue, waiting. An input admitted to start stays in
    // startingInputIds only while it is queued and not yet carried by a run.
    if !fold.starting_input_ids.is_empty() {
        let delivered_id = match &line.event {
            LogEvent::InputDelivered(e) => Some(&e.input_id),
            _ => None,
        };
        let (queued, active) = (&fold.queued_inputs, &fold.active_run_input_ids);
        fold.starting_input_ids.retain(|id| {
            delivered_id != Some(id)
                && queued.iter().any(|q| &q.input_id == id)
                && !active.contains(id)
        });
        shrink_if_empty(&mut fold.starting_input_ids);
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
                for connector in &e.connectors {
                    if !set.contains(connector) {
                        set.push(connector.clone());
                    }
                }
                set.sort();
                set.dedup();
            }
        }
        LogEvent::GoalUpdated(e) => {
            if card.goal != e.goal {
                card.goal.clone_from(&e.goal);
            }
        }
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
        LogEvent::BranchSwitched(e) => apply_branch_switched(card, fold, line, e),
        LogEvent::ProviderSwitched(e) => apply_provider_switched(card, fold, line, e),
        // The steer send boundary: the input leaves the queue and waits in pendingSteers until
        // input.delivered {as: steer} settles it or its run ends (then it is held for resend).
        LogEvent::InputSteering(e) => {
            if let Some(input) = take_input_by_id(&mut fold.queued_inputs, &e.input_id) {
                fold.pending_steers.push(input);
            }
        }
        // The engine confirmed it consumed an accepted steer during the active run: remove it
        // from steeredInputs so a later crash/restart does not treat it as unread.
        LogEvent::InputSteerRead(e) => {
            fold.steered_inputs.retain(|q| q.input_id != e.input_id);
            shrink_if_empty(&mut fold.steered_inputs);
        }
        LogEvent::ThreadChanged(e) => apply_thread_changed(card, fold, e),
        LogEvent::InputAccepted(e) => apply_input_accepted(card, fold, line, e),
        LogEvent::InputChanged(e) => apply_input_changed(card, fold, line, e),
        LogEvent::InputDelivered(e) => apply_input_delivered(card, fold, line, e),
        LogEvent::RunStarted(e) => apply_run_started(card, fold, line, e),
        LogEvent::RunAccepted(e) => apply_run_accepted(card, fold, e),
        LogEvent::ItemCompleted(e) => apply_item_completed(card, fold, line, e),
        LogEvent::RequestOpened(e) => apply_request_opened(fold, line, e),
        LogEvent::RequestResolved(e) => apply_request_resolved(fold, e),
        LogEvent::RunFinished(e) => apply_run_finished(card, fold, line, e),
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
            shrink_if_empty(&mut fold.running_child_ids);
            shrink_if_empty(&mut fold.running_child_registrations);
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
        assign_str(&mut card.updated_at, &line.at);
    }
    refresh_status(card, fold);
}

fn apply_branch_switched(
    card: &mut ThreadCard,
    fold: &mut Fold,
    line: &LogLine,
    e: &BranchSwitched,
) {
    card.persistence_paused_run_id = None;
    if card.engine_ref != e.engine_ref {
        card.engine_ref.clone_from(&e.engine_ref);
    }
    card.context_usage = None;
    card.goal = None;
    card.has_delivered_conversation = Some(e.active_head_run_id.is_some());
    fold.pending_handoff = None;
    let wants_carryover = e.execution_mode == BranchExecutionMode::ContextCarryover;
    let bs = fold.branch_state.get_or_insert(BranchFoldState {
        active_head_run_id: None,
        pending_carryover: None,
        switch_count: 0,
    });
    sync_opt_newtype(&mut bs.active_head_run_id, e.active_head_run_id.as_ref());
    bs.pending_carryover = if wants_carryover {
        match (bs.pending_carryover.take(), e.active_head_run_id.as_ref()) {
            (Some(mut existing), Some(target)) => {
                existing.branch_seq = line.seq;
                assign_str(&mut existing.target_head_run_id.0, target.as_str());
                Some(existing)
            }
            (None, Some(target)) => Some(PendingBranchCarryover {
                branch_seq: line.seq,
                target_head_run_id: target.clone(),
            }),
            (_, None) => None,
        }
    } else {
        None
    };
    bs.switch_count = bs.switch_count.saturating_add(1);
}

/// G16 (C5-24): the engine follows the move, the old native session never resumes (the next
/// run.started records the new engine ref), and the move waits in pendingHandoff until the handoff
/// item with its id settles. Consecutive moves before a turn runs (A -> B -> C or A -> B -> A)
/// supersede the pending handoff id while preserving the original source provider/model from A. A
/// failed handoff does not undo the move.
fn apply_provider_switched(
    card: &mut ThreadCard,
    fold: &mut Fold,
    line: &LogLine,
    e: &ProviderSwitched,
) {
    card.persistence_paused_run_id = None;
    assign_str(
        &mut card.engine.provider_instance_id.0,
        e.provider_instance_id.as_str(),
    );
    if card.engine.model_selection != e.model_selection {
        card.engine.model_selection.clone_from(&e.model_selection);
    }
    card.engine_ref = None;
    match fold.pending_handoff.as_mut() {
        Some(prev) => {
            assign_str(
                &mut prev.context_handoff_id.0,
                e.context_handoff_id.as_str(),
            );
            assign_str(
                &mut prev.to_provider_instance_id.0,
                e.provider_instance_id.as_str(),
            );
            if prev.strategy != e.strategy {
                prev.strategy.clone_from(&e.strategy);
            }
            assign_str(&mut prev.at, &line.at);
        }
        None => {
            fold.pending_handoff = Some(PendingHandoff {
                context_handoff_id: e.context_handoff_id.clone(),
                from_provider_instance_id: e.from_provider_instance_id.clone(),
                from_model_selection: e.from_model_selection.clone(),
                to_provider_instance_id: e.provider_instance_id.clone(),
                strategy: e.strategy.clone(),
                at: line.at.clone(),
            });
        }
    }
    if let Some(bs) = fold.branch_state.as_mut() {
        bs.pending_carryover = None;
    }
}

fn apply_thread_changed(card: &mut ThreadCard, fold: &mut Fold, e: &ThreadChanged) {
    apply_some_patch(
        &mut card.organized_parent_thread_id,
        &e.organized_parent_thread_id,
    );
    apply_patch(&mut card.project_id, &e.project_id);
    if let Some(registration) = &e.child_registration {
        fold.running_child_registrations
            .retain(|r| r.child_thread_id != registration.child_thread_id);
        fold.running_child_registrations.push(registration.clone());
    }
    apply_patch(&mut fold.report, &e.report);
    apply_some_patch(&mut card.title_regeneration, &e.title_regeneration);
    if let Some(result) = &e.last_title_regeneration {
        if card
            .title_regeneration
            .as_ref()
            .is_some_and(|p| p.request_id == result.request_id)
        {
            card.title_regeneration = None;
        }
        assign_some(&mut card.last_title_regeneration, result);
    }
    if let Some(id) = &e.provider_instance_id
        && id != &card.engine.provider_instance_id
    {
        card.persistence_paused_run_id = None;
        assign_str(&mut card.engine.provider_instance_id.0, id.as_str());
    }
    if let Some(title) = &e.title {
        assign_str(
            &mut card.title,
            clamp_chars_slice(title, CARD_TITLE_MAX_CHARS),
        );
    }
    if let Some(selection) = &e.model_selection
        && selection != &card.engine.model_selection
    {
        card.persistence_paused_run_id = None;
        card.engine.model_selection.clone_from(selection);
    }
    apply_patch(&mut card.engine.runtime_mode, &e.runtime_mode);
    apply_some_patch(&mut card.engine.interaction_mode, &e.interaction_mode);
    apply_patch(&mut card.follow_up_mode, &e.follow_up_mode);
    apply_patch(&mut card.archived_at, &e.archived_at);
    apply_patch(&mut card.pinned_at, &e.pinned_at);
    apply_patch(&mut card.pin_order_key, &e.pin_order_key);
    apply_patch(&mut card.workspace, &e.workspace);
    apply_patch(&mut card.snoozed_until, &e.snoozed_until);
    apply_patch(&mut card.snoozed_at, &e.snoozed_at);
    apply_patch(&mut card.last_snooze_wake_at, &e.last_snooze_wake_at);
    apply_patch(&mut card.settled_at, &e.settled_at);
    apply_patch(&mut card.unsettled_at, &e.unsettled_at);
    apply_patch(&mut card.settled_override, &e.settled_override);
    apply_patch(
        &mut card.auto_settle_disabled_at,
        &e.auto_settle_disabled_at,
    );
    apply_patch(&mut card.forked_from, &e.forked_from);
    apply_patch(&mut card.title_source, &e.title_source);
    apply_patch(&mut card.parent, &e.parent);
    apply_patch(&mut card.launched_by, &e.launched_by);
    apply_patch(&mut card.kind, &e.kind);
    // B-08: the fence only goes up (an unknown value counts as fenced).
    if let Some(fence) = &e.execution_fence
        && card.execution_fence.is_none()
    {
        card.execution_fence.clone_from(fence);
    }
    apply_some_patch(&mut card.bot_api_origin, &e.bot_api_origin);
    apply_some_patch(&mut card.origin_client, &e.origin_client);
    apply_some_patch(&mut card.external_job_id, &e.external_job_id);
}

fn is_known_input(fold: &Fold, id: &InputId) -> bool {
    fold.queued_inputs.iter().any(|q| &q.input_id == id)
        || fold.steered_inputs.iter().any(|q| &q.input_id == id)
        || fold.pending_steers.iter().any(|q| &q.input_id == id)
        || fold
            .held_inputs
            .iter()
            .any(|h| h.inputs.iter().any(|q| &q.input_id == id))
}

fn apply_input_accepted(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine, e: &InputAccepted) {
    card.persistence_paused_run_id = None;
    if e.from.is_human() {
        record_activity(card, &line.at);
    }
    fold.counters.inputs += 1;
    if !is_known_input(fold, &e.input_id) {
        // C5-34: any source (person, child result, system) moves it.
        assign_opt_iso(&mut card.latest_user_message_at, &line.at);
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

fn apply_input_changed(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine, e: &InputChanged) {
    if e.starts_run == Some(false) {
        fold.starting_input_ids.retain(|id| id != &e.input_id);
        shrink_if_empty(&mut fold.starting_input_ids);
    }
    if e.cancelled == Some(true) {
        take_input_by_id(&mut fold.queued_inputs, &e.input_id);
    } else if let Some(pos) = fold
        .queued_inputs
        .iter()
        .position(|q| q.input_id == e.input_id)
    {
        if let Some(text) = &e.text {
            assign_str(&mut fold.queued_inputs[pos].text, text);
            // Replacing a queued input's text drops its previous structured context records so a
            // mention removed during edit never stays active as a binding hint or prompt block.
            fold.queued_inputs[pos].context_records.clear();
            shrink_if_empty(&mut fold.queued_inputs[pos].context_records);
            // C5-34: replacing a queued input's text moves it (v1 message.updated).
            assign_opt_iso(&mut card.latest_user_message_at, &line.at);
        }
        if let Some(mode) = &e.mode
            && fold.queued_inputs[pos].mode != *mode
        {
            fold.queued_inputs[pos].mode.clone_from(mode);
        }
        if let Some(to) = e.position {
            let item = fold.queued_inputs.remove(pos);
            let to = (to as usize).min(fold.queued_inputs.len());
            fold.queued_inputs.insert(to, item);
        }
    }
}

fn apply_input_delivered(
    card: &mut ThreadCard,
    fold: &mut Fold,
    line: &LogLine,
    e: &InputDelivered,
) {
    match e.outcome {
        DeliveryOutcome::Accepted => {
            let taken = if e.delivered_as == DeliveredAs::Steer {
                take_input_by_id(&mut fold.pending_steers, &e.input_id)
                    .or_else(|| take_input_by_id(&mut fold.queued_inputs, &e.input_id))
            } else {
                take_input_by_id(&mut fold.queued_inputs, &e.input_id)
            };
            let active_turn = e.delivered_as != DeliveredAs::Steer && is_active(fold, &e.run_id);
            let needs_carryover_check = active_turn
                && e.delivered_as == DeliveredAs::Turn
                && fold.active_run_input_ids.contains(&e.input_id)
                && fold
                    .branch_state
                    .as_ref()
                    .is_some_and(|bs| bs.pending_carryover.is_some());
            let ordinary = (card.has_delivered_conversation != Some(true) || needs_carryover_check)
                .then(|| {
                    taken
                        .as_ref()
                        .and_then(|input| ordinary_queued_input(card, input))
                })
                .flatten();
            note_delivery(card, ordinary, &e.delivered_as);
            // An accepted steer is kept until the next run.started: the engine can still
            // cancel it, and then it comes back as a followup (owner decision 2026-11-29).
            if e.delivered_as == DeliveredAs::Steer
                && let Some(input) = taken
            {
                fold.steered_inputs.push(input);
            }
            if active_turn {
                fold.active_run_reached_engine = true;
                // Clear pending Track B branch carryover only on confirmed delivery of an
                // ordinary turn input belonging to this active run (never on bare `/compact`,
                // goal-only `RunAccepted`, or declined starts).
                if needs_carryover_check
                    && ordinary != Some(false)
                    && let Some(bs) = fold.branch_state.as_mut()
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
            if e.delivered_as == DeliveredAs::Steer {
                if let Some(input) = take_input_by_id(&mut fold.pending_steers, &e.input_id) {
                    fold.queued_inputs.insert(0, input);
                }
                // Declined while still queued: it stays queued. Declined after the engine had
                // accepted it (a cancelled steer): back to the END of the queue as a followup,
                // like v1 re-dispatching the same message (Orchestrator.ts:5004-5030).
                if !fold.queued_inputs.iter().any(|q| q.input_id == e.input_id)
                    && let Some(mut input) = take_input_by_id(&mut fold.steered_inputs, &e.input_id)
                {
                    input.mode = InputMode::Followup;
                    fold.queued_inputs.push(input);
                }
            }
        }
        DeliveryOutcome::Refused => {
            // Fails closed: the input leaves the queue and is never retried.
            fold.active_run_input_ids.retain(|id| id != &e.input_id);
            take_input_by_id(&mut fold.queued_inputs, &e.input_id);
            if e.delivered_as == DeliveredAs::Steer {
                take_input_by_id(&mut fold.pending_steers, &e.input_id);
            }
        }
        DeliveryOutcome::KnownUnknown | DeliveryOutcome::Unknown(_) => {
            fold.active_run_input_ids.retain(|id| id != &e.input_id);
            // Only a steer outcome settles a pending steer; a turn (or an unknown 'as', folded
            // as a turn) leaves it in its send window for its own outcome or the run's end.
            let taken = if e.delivered_as == DeliveredAs::Steer {
                take_input_by_id(&mut fold.pending_steers, &e.input_id)
                    .or_else(|| take_input_by_id(&mut fold.queued_inputs, &e.input_id))
                    .or_else(|| take_input_by_id(&mut fold.steered_inputs, &e.input_id))
            } else {
                take_input_by_id(&mut fold.queued_inputs, &e.input_id)
            };
            if let Some(input) = taken {
                let i = ensure_resend(fold, &e.run_id, &line.at);
                fold.held_inputs[i].inputs.push(input);
            }
        }
    }
}

fn apply_run_started(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine, e: &RunStarted) {
    card.persistence_paused_run_id = None;
    if card.kind != ThreadKind::Bot {
        record_activity(card, &line.at);
    }
    fold.report = None;
    sync_opt_newtype(&mut fold.active_run_id, Some(&e.run_id));
    // C5-25: the line's own `at`, copied exactly. `LogLine.at` is unchecked, so a malformed
    // legacy value leaves the start unknown instead of an invalid IsoDateTime.
    assign_opt_iso(&mut fold.active_run_started_at, &line.at);
    fold.active_run_input_ids.clone_from(&e.input_ids);
    fold.active_run_reached_engine = false;
    // Steers of earlier runs can no longer come back.
    fold.steered_inputs.clear();
    shrink_if_empty(&mut fold.steered_inputs);
    fold.counters.runs += 1;
    apply_some_patch(&mut card.engine_ref, &e.engine_ref);
    if let Some(bs) = fold.branch_state.as_mut() {
        sync_opt_newtype(&mut bs.active_head_run_id, Some(&e.run_id));
    }
}

fn apply_run_accepted(card: &mut ThreadCard, fold: &mut Fold, e: &RunAccepted) {
    if is_active(fold, &e.run_id) {
        fold.active_run_reached_engine = true;
        // Older logs can contain run.accepted without the later delivery record. Until that
        // record (or a completed user item) proves the payload, do not call such a history empty.
        if card.has_delivered_conversation == Some(false)
            && fold
                .queued_inputs
                .iter()
                .filter(|q| fold.active_run_input_ids.contains(&q.input_id))
                .any(|q| ordinary_queued_input(card, q) != Some(false))
        {
            card.has_delivered_conversation = None;
        }
    }
}

fn apply_item_completed(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine, e: &ItemCompleted) {
    fold.counters.items += 1;
    if let TurnItemBody::UserMessage {
        text, attachments, ..
    } = &e.item.body
        && ordinary_input(card, text, !attachments.is_empty()) == Some(true)
    {
        card.has_delivered_conversation = Some(true);
    }
    // The handoff item of the pending move settles it (ready or failed); one with another id only
    // records its own item.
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
    // A late item (its run already finished, e.g. a background subagent) is kept in the log under
    // its origin run but changes neither the restart evidence nor the excerpt, so it cannot
    // replace a newer run's answer.
    if is_active(fold, &e.run_id) {
        fold.active_run_reached_engine = true;
        if let TurnItemBody::AssistantMessage { phase, text, .. } = &e.item.body
            && !(card.kind == ThreadKind::Bot && is_working_note(phase.as_ref()))
        {
            note_excerpt(card, text, &line.at);
        }
    }
}

fn apply_request_opened(fold: &mut Fold, line: &LogLine, e: &RequestOpened) {
    // An engine request is evidence the run reached the engine; the host's own resend request
    // (start failure, unknown steer) is not.
    if e.kind != RequestKind::Resend && e.run_id.as_ref().is_some_and(|run| is_active(fold, run)) {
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
            let opened_at = std::mem::take(&mut existing.opened_at);
            existing.clone_from(e);
            existing.opened_at = opened_at;
        }
    } else {
        let mut request = e.clone();
        request.opened_at = Some(line.at.clone());
        fold.open_requests.push(request);
    }
}

fn apply_request_resolved(fold: &mut Fold, e: &RequestResolved) {
    fold.open_requests.retain(|r| r.request_id != e.request_id);
    shrink_if_empty(&mut fold.open_requests);
    if let Some(i) = fold
        .held_inputs
        .iter()
        .position(|h| h.request_id == e.request_id)
    {
        let hold = fold.held_inputs.remove(i);
        shrink_if_empty(&mut fold.held_inputs);
        if e.outcome == RequestOutcome::Resend {
            if fold.queued_inputs.is_empty() {
                fold.queued_inputs = hold.inputs;
            } else if !hold.inputs.is_empty() {
                let mut inputs = hold.inputs;
                inputs.reserve(fold.queued_inputs.len());
                inputs.append(&mut fold.queued_inputs);
                fold.queued_inputs = inputs;
            }
        }
    }
}

fn apply_run_finished(card: &mut ThreadCard, fold: &mut Fold, line: &LogLine, e: &RunFinished) {
    // The run's native agents that never reported an end end with it (late items for them still
    // update their entry afterwards). A newer build's status is left as is.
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
    assign_opt_str(&mut card.latest_run_completed_at, Some(&line.at));
    card.latest_run_outcome = Some(match (&e.outcome, &e.stopped_by) {
        (RunOutcome::Interrupted, Some(StoppedBy::Person)) => LatestRunOutcome::StoppedByPerson,
        (RunOutcome::Interrupted, Some(StoppedBy::ToolsChanged)) => LatestRunOutcome::ToolsChanged,
        (RunOutcome::Completed, _) => LatestRunOutcome::Completed,
        (RunOutcome::Failed, _) => LatestRunOutcome::Failed,
        (RunOutcome::Interrupted, _) => LatestRunOutcome::Interrupted,
        (RunOutcome::KnownUnknown | RunOutcome::Unknown(_), _) => LatestRunOutcome::KnownUnknown,
    });
    assign_opt_str(
        &mut card.latest_run_reason,
        e.reason
            .as_deref()
            .map(|r| clamp_chars_slice(r, goat2_contracts::limits::LATEST_RUN_REASON_MAX_CHARS)),
    );
    if is_active(fold, &e.run_id) {
        let persistence_paused = e.outcome == RunOutcome::Interrupted
            && e.stopped_by == Some(StoppedBy::PersistencePause)
            && fold.active_run_reached_engine
            && card.engine_ref.is_some()
            && card.engine.model_selection.persistence_mode() == Some(true);
        sync_opt_newtype(
            &mut card.persistence_paused_run_id,
            persistence_paused.then_some(&e.run_id),
        );
        apply_some_patch(&mut card.context_usage, &e.token_usage);
        let run_inputs = std::mem::take(&mut fold.active_run_input_ids);
        // The host opens resend:<runId> just before run.finished when the engine could not start
        // the run (start failure or a declined start): nothing reached the engine, so the inputs
        // wait for the person's resend or drop instead of staying queued forever.
        let resend_open = fold
            .open_requests
            .iter()
            .any(|r| is_resend_request_id(&r.request_id, &e.run_id));
        let is_unknown_outcome =
            matches!(e.outcome, RunOutcome::KnownUnknown | RunOutcome::Unknown(_));
        if fold.active_run_reached_engine {
            for id in &run_inputs {
                take_input_by_id(&mut fold.queued_inputs, id);
            }
            if is_unknown_outcome {
                ensure_resend(fold, &e.run_id, &line.at);
            }
        } else if is_unknown_outcome || resend_open {
            let i = ensure_resend(fold, &e.run_id, &line.at);
            for id in &run_inputs {
                if let Some(input) = take_input_by_id(&mut fold.queued_inputs, id) {
                    fold.held_inputs[i].inputs.push(input);
                }
            }
        }
        // Steers still in their send window may have reached the engine: held for the person to
        // resend or drop, never delivered again by themselves.
        if !fold.pending_steers.is_empty() {
            let pending = std::mem::take(&mut fold.pending_steers);
            let i = ensure_resend(fold, &e.run_id, &line.at);
            fold.held_inputs[i].inputs.extend(pending);
        }
        // Move the owned active_run_id directly into last_settled_turn_id (we verified
        // is_active(fold, &e.run_id) above, so active_run_id holds e.run_id).
        fold.last_settled_turn_id = fold.active_run_id.take();
        fold.active_run_started_at = None;
        fold.active_run_reached_engine = false;
        assign_some(&mut fold.last_run_outcome, &e.outcome);
    }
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
        Cow::Owned(mut rest) => {
            let trimmed_len = rest.trim_end().len();
            if trimmed_len == 0 {
                return;
            }
            // The line break before a directive goes with it.
            rest.truncate(trimmed_len);
            Cow::Owned(rest)
        }
        whole => whole,
    };
    let shown = goat2_contracts::inline_marks::strip_inline_marks(&shown);
    if card.kind == ThreadKind::Bot {
        // Only visible words move a bot in the roster. A run can end silently after a real result.
        let Some(reply) = silence::visible_bot_reply(&shown) else {
            return;
        };
        record_activity(card, at);
        assign_str(
            &mut card.latest_answer_excerpt,
            clamp_chars_slice(&reply, CARD_EXCERPT_MAX_CHARS),
        );
    } else {
        assign_str(
            &mut card.latest_answer_excerpt,
            clamp_chars_slice(&shown, CARD_EXCERPT_MAX_CHARS),
        );
    }
}
