//! The card fold: how each log line changes the card and the contract [Fold].
//!
//! The fold is total: it never fails, so any valid log can be replayed. The store validates events
//! before it appends them (see `Store::append`).

use crate::contract::*;

/// Request id of a run's resend request: an unknown run, an unknown or pending steer, or a run
/// the engine could not start.
pub fn resend_request_id(run: &RunId) -> RequestId {
    RequestId::new(format!("resend:{}", run.as_str()))
}

/// A line's `at` as an IsoDateTime, copied exactly. `LogLine.at` is unchecked, so a malformed
/// legacy value gives None (unknown) instead of an invalid IsoDateTime.
fn iso(at: &str) -> Option<goat2_contracts::IsoDateTime> {
    goat2_contracts::serde_util::is_rfc3339(at).then(|| goat2_contracts::IsoDateTime(at.to_owned()))
}

/// Card and fold right after `thread.created` (seq 1).
pub fn initial(
    id: &ThreadId,
    created: &ThreadCreated,
    epoch: &Epoch,
    seq: u64,
    at: &str,
) -> (ThreadCard, Fold) {
    let card = ThreadCard {
        interaction_mode: Default::default(),
        title_regeneration: None,
        last_title_regeneration: None,
        machine: None,
        fenced: None,
        handoff_pending: None,
        id: id.clone(),
        kind: created.kind.clone(),
        title: clamp_chars(&created.title, CARD_TITLE_MAX_CHARS),
        project_id: created.project_id.clone(),
        bot_id: created.bot_id.clone(),
        parent: created.parent.clone(),
        launched_by: created.launched_by.clone(),
        side_chat_of: created.side_chat_of.clone(),
        engine: created.engine.clone(),
        engine_ref: created.engine_ref.clone(),
        status: ThreadStatus::Idle,
        needs_you: None,
        active_run_id: None,
        active_run_started_at: None,
        // C5-34: the thread.created line's own `at`, set once (absent if it is not a timestamp).
        created_at: iso(at),
        latest_user_message_at: None,
        latest_answer_excerpt: String::new(),
        children: ChildCounts::default(),
        follow_up_mode: created.follow_up_mode.clone(),
        archived_at: None,
        pinned_at: None,
        pin_order_key: None,
        workspace: created.workspace.clone(),
        snoozed_until: None,
        snoozed_at: None,
        settled_at: None,
        unsettled_at: None,
        settled_override: None,
        auto_settle_disabled_at: None,
        forked_from: created.forked_from.clone(),
        title_source: None,
        needs_you_at: None,
        last_activity_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        last_snooze_wake_at: None,
        updated_at: at.to_owned(),
        epoch: epoch.clone(),
        applied_seq: seq,
        card_seq: 0,
        open_asks: 0,
        unread: false,
        context_usage: None,
        open_resends: None,
    };
    // Native agent history is tracked from the thread's first line.
    let fold = Fold {
        native_agents_from: Some(seq),
        ..Fold::default()
    };
    (card, fold)
}

/// Native agents a fold keeps (lane C C5-8: the newest 256 by lastSeq).
pub const NATIVE_AGENTS_MAX: usize = 256;
const NATIVE_TEXT_MAX_CHARS: usize = 200;

/// The summary's driver: the body's driver slug when it names a driver on its own, else the
/// thread's own engine driver when the slug is that driver's kind (an ACP registry agent writes
/// `acpRegistry`; its agent id is on the thread's engine ref).
fn native_driver(card: &ThreadCard, slug: &str) -> Option<EngineDriver> {
    serde_json::from_value::<EngineDriver>(serde_json::Value::String(slug.to_owned()))
        .ok()
        .or_else(|| {
            card.engine_ref
                .as_ref()
                .map(|r| &r.driver)
                .filter(|d| d.driver_kind() == slug)
                .cloned()
        })
}

fn native_text(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty())
        .map(|s| clamp_chars(s, NATIVE_TEXT_MAX_CHARS))
}

/// Note a native subagent item (C5-8 store contract): one entry per (driver, subagentId), updated
/// by every `item.completed` for it (late items too), first seq/at fixed, the newest
/// [NATIVE_AGENTS_MAX] by lastSeq kept and evictions counted. An item the contract cannot hold
/// (no driver, an empty or overlong id, a line time that is not RFC 3339) is left out. The body
/// names no model, so `model` stays absent.
fn note_native_agent(card: &ThreadCard, fold: &mut Fold, line: &LogLine, e: &ItemCompleted) {
    let TurnItemBody::Subagent {
        subagent_id,
        driver,
        child_thread_id,
        prompt,
        ..
    } = &e.item.body
    else {
        return;
    };
    if subagent_id.is_empty()
        || subagent_id.encode_utf16().count() > 256
        || !goat2_contracts::serde_util::is_rfc3339(&line.at)
    {
        return;
    }
    let Some(driver) = native_driver(card, driver) else {
        return;
    };
    let title = native_text(e.item.title.as_deref());
    let task = native_text(Some(prompt));
    // C5-10: the item that last updated the entry, and the one that created it. An id the contract
    // cannot carry (empty, over 256 UTF-16 units) is left out rather than breaking card.json.
    let item_id = Some(&e.item.id)
        .filter(|id| !id.as_str().is_empty() && id.as_str().encode_utf16().count() <= 256)
        .cloned();
    if let Some(entry) = fold
        .native_agents
        .iter_mut()
        .find(|a| a.driver == driver && &a.subagent_id == subagent_id)
    {
        entry.run_id = e.run_id.clone();
        entry.status = e.item.status.clone();
        entry.title = title;
        entry.task = task;
        entry.child_thread_id = child_thread_id.clone();
        entry.last_seq = line.seq;
        entry.last_at = line.at.clone();
        entry.item_id = item_id;
        entry.item_ordinal = Some(e.item.ordinal);
        return;
    }
    fold.native_agents.push(NativeAgentSummary {
        driver,
        subagent_id: subagent_id.clone(),
        run_id: e.run_id.clone(),
        status: e.item.status.clone(),
        title,
        task,
        model: None,
        item_id: item_id.clone(),
        first_item_id: item_id,
        item_ordinal: Some(e.item.ordinal),
        child_thread_id: child_thread_id.clone(),
        first_seq: line.seq,
        last_seq: line.seq,
        first_at: line.at.clone(),
        last_at: line.at.clone(),
    });
    while fold.native_agents.len() > NATIVE_AGENTS_MAX {
        let oldest = fold
            .native_agents
            .iter()
            .enumerate()
            .min_by_key(|(_, a)| a.last_seq)
            .map(|(i, _)| i)
            .unwrap_or(0);
        fold.native_agents.remove(oldest);
        fold.native_agents_truncated = fold.native_agents_truncated.saturating_add(1);
    }
}

fn take_queued(fold: &mut Fold, id: &InputId) -> Option<QueuedInput> {
    let pos = fold.queued_inputs.iter().position(|q| &q.input_id == id)?;
    Some(fold.queued_inputs.remove(pos))
}

fn take_pending_steer(fold: &mut Fold, id: &InputId) -> Option<QueuedInput> {
    let pos = fold.pending_steers.iter().position(|q| &q.input_id == id)?;
    Some(fold.pending_steers.remove(pos))
}

/// Index of the hold for `run`, creating it and its `resend` request if needed.
fn ensure_resend(fold: &mut Fold, run: &RunId, at: &str) -> usize {
    let request_id = resend_request_id(run);
    if !fold
        .open_requests
        .iter()
        .any(|r| r.request_id == request_id)
    {
        fold.open_requests.push(RequestOpened {
            computer_use_app: None,
            opened_at: Some(at.to_owned()),
            request_id: request_id.clone(),
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Resend,
            summary: clamp_chars(
                &format!("Run {run} may not have reached the engine. Resend or drop it."),
                NEEDS_YOU_SUMMARY_MAX_CHARS,
            ),
            options: None,
            recommended: None,
            context: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        });
    }
    if let Some(i) = fold.held_inputs.iter().position(|h| &h.run_id == run) {
        return i;
    }
    fold.held_inputs.push(HeldInputs {
        request_id,
        run_id: run.clone(),
        inputs: Vec::new(),
    });
    fold.held_inputs.len() - 1
}

fn timestamp(value: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()
}

fn record_activity(card: &mut ThreadCard, at: &str) {
    if timestamp(at).is_some_and(|new| {
        card.last_activity_at
            .as_deref()
            .and_then(timestamp)
            .is_none_or(|old| new > old)
    }) {
        card.last_activity_at = Some(at.to_owned());
    }
}

fn is_active(fold: &Fold, run: &RunId) -> bool {
    fold.active_run_id.as_ref() == Some(run)
}

/// Apply one line. `thread.created` after seq 1 and `checkpoint` lines change nothing but
/// `appliedSeq` / `updatedAt`: the store never restores its own state from a checkpoint.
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
        LogEvent::ThreadCreated(_) | LogEvent::Checkpoint(_) => {}
        // G16 (C5-24): the engine follows the move, the old native session never resumes (the
        // next run.started records the new engine ref), and the move waits in pendingHandoff
        // until the handoff item with its id settles. Consecutive moves before a turn runs
        // (A -> B -> C or A -> B -> A) supersede the pending handoff id while preserving the
        // original source provider/model from A. A failed handoff does not undo the move.
        LogEvent::ProviderSwitched(e) => {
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
        }
        // The steer send boundary: the input leaves the queue and waits in pendingSteers until
        // input.delivered {as: steer} settles it or its run ends (then it is held for resend).
        LogEvent::InputSteering(e) => {
            if let Some(input) = take_queued(fold, &e.input_id) {
                fold.pending_steers.push(input);
            }
        }
        LogEvent::ThreadChanged(e) => {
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
                card.engine.provider_instance_id = id.clone();
            }
            if let Some(title) = &e.title {
                card.title = clamp_chars(title, CARD_TITLE_MAX_CHARS);
            }
            if let Some(selection) = &e.model_selection {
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
            if let Some(value) = &e.kind {
                card.kind = value.clone();
            }
        }
        LogEvent::InputAccepted(e) => {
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
                // An accepted steer is kept until the next run.started: the engine can still
                // cancel it, and then it comes back as a followup (owner decision 2026-11-29).
                if e.delivered_as == DeliveredAs::Steer
                    && let Some(input) = taken
                {
                    fold.steered_inputs.push(input);
                }
                if e.delivered_as != DeliveredAs::Steer && is_active(fold, &e.run_id) {
                    fold.active_run_reached_engine = true;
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
                    take_pending_steer(fold, &e.input_id).or_else(|| take_queued(fold, &e.input_id))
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
            record_activity(card, &line.at);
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
        }
        LogEvent::RunAccepted(e) => {
            if is_active(fold, &e.run_id) {
                fold.active_run_reached_engine = true;
            }
        }
        LogEvent::ItemCompleted(e) => {
            fold.counters.items += 1;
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
                if let TurnItemBody::AssistantMessage { text, .. } = &e.item.body {
                    card.latest_answer_excerpt = clamp_chars(text, CARD_EXCERPT_MAX_CHARS);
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
            if !fold
                .open_requests
                .iter()
                .any(|r| r.request_id == e.request_id)
            {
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
            record_activity(card, &line.at);
            card.latest_run_completed_at = Some(line.at.clone());
            card.latest_run_outcome = Some(match (&e.outcome, &e.stopped_by) {
                (RunOutcome::Interrupted, Some(StoppedBy::Person)) => {
                    LatestRunOutcome::StoppedByPerson
                }
                (RunOutcome::Completed, _) => LatestRunOutcome::Completed,
                (RunOutcome::Failed, _) => LatestRunOutcome::Failed,
                (RunOutcome::Interrupted, _) => LatestRunOutcome::Interrupted,
                (RunOutcome::KnownUnknown | RunOutcome::Unknown(_), _) => {
                    LatestRunOutcome::KnownUnknown
                }
            });
            if is_active(fold, &e.run_id) {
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
            }
        }
        LogEvent::ChildStarted(e) => {
            // The bot's own record of its children (the host reports unreported ones at restart).
            // The card's ChildCounts are derived by the store from the children themselves.
            if !fold.running_child_ids.contains(&e.child_thread_id) {
                fold.running_child_ids.push(e.child_thread_id.clone());
            }
        }
        LogEvent::ChildReported(e) => {
            fold.running_child_ids.retain(|id| id != &e.child_thread_id);
        }
        LogEvent::UserNotified(e) => {
            card.latest_answer_excerpt = clamp_chars(&e.text, CARD_EXCERPT_MAX_CHARS);
        }
    }
    card.applied_seq = line.seq;
    card.updated_at = line.at.clone();
    refresh_status(card, fold);
}

/// Card status precedence (docs/structure/20_data.md): open request (incl. an unresolved unknown run,
/// kind `resend`) -> needs_you; active run -> running; a failed workspace preparation -> failed
/// (its input waits for Retry, nothing runs; v1 marks that run failed, threadStatus.ts:105);
/// queued inputs -> queued; last run failed -> failed; else idle.
pub fn refresh_status(card: &mut ThreadCard, fold: &Fold) {
    refresh_counts(card, fold);
    if let Some(request) = fold.open_requests.last() {
        card.status = ThreadStatus::NeedsYou;
        card.needs_you = Some(NeedsYou {
            kind: request.kind.clone(),
            summary: clamp_chars(&request.summary, NEEDS_YOU_SUMMARY_MAX_CHARS),
        });
        return;
    }
    card.needs_you = None;
    card.status = if fold.active_run_id.is_some() {
        ThreadStatus::Running
    } else if card
        .workspace
        .as_ref()
        .is_some_and(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Failed))
    {
        ThreadStatus::Failed
    } else if !fold.queued_inputs.is_empty() {
        ThreadStatus::Queued
    } else if fold.last_run_outcome == Some(RunOutcome::Failed) {
        ThreadStatus::Failed
    } else {
        ThreadStatus::Idle
    };
}

/// The request counts on the card, derived from the fold: `openAsks` (open requests except the
/// store's own `resend` holds and usage limits, the bot's needs-you strip only, docs/structure/71
/// section 1) and `openResends` (open `resend` holds, absent when 0). Returns true when a count
/// changed, e.g. for a card cached by a build older than a count (step 3h-2 `openResends`).
pub fn refresh_counts(card: &mut ThreadCard, fold: &Fold) -> bool {
    let before = (
        card.open_asks,
        card.open_resends,
        card.needs_you_at.clone(),
        card.active_run_id.clone(),
        card.active_run_started_at.clone(),
        card.handoff_pending.clone(),
    );
    // C5-9: the card names the active run (absent when none), from the fold like the counts, so a
    // card cached by an older build is corrected wherever it is loaded.
    card.active_run_id = fold.active_run_id.clone();
    // C5-25: and when it started (absent when unknown, e.g. a run resumed from an older checkpoint).
    card.active_run_started_at = fold.active_run_started_at.clone();
    // G16: the card names a pending provider move so the host finds it from the cards at start.
    card.handoff_pending = fold.pending_handoff.as_ref().map(|p| HandoffPending {
        context_handoff_id: p.context_handoff_id.clone(),
    });
    let counted = fold
        .open_requests
        .iter()
        .filter(|r| r.kind != RequestKind::UsageLimit);
    card.needs_you_at = if counted
        .clone()
        .any(|r| r.opened_at.as_deref().and_then(timestamp).is_none())
    {
        None
    } else {
        counted
            .filter_map(|r| {
                r.opened_at
                    .as_ref()
                    .and_then(|at| timestamp(at).map(|instant| (instant, at)))
            })
            .min_by_key(|(instant, _)| *instant)
            .map(|(_, at)| at.clone())
    };
    card.open_asks = fold
        .open_requests
        .iter()
        .filter(|r| r.kind != RequestKind::Resend && r.kind != RequestKind::UsageLimit)
        .count() as u32;
    let resends = fold
        .open_requests
        .iter()
        .filter(|r| r.kind == RequestKind::Resend)
        .count() as u32;
    card.open_resends = (resends > 0).then_some(resends);
    before
        != (
            card.open_asks,
            card.open_resends,
            card.needs_you_at.clone(),
            card.active_run_id.clone(),
            card.active_run_started_at.clone(),
            card.handoff_pending.clone(),
        )
}
